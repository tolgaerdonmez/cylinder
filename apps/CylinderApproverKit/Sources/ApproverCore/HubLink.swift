// The one place that knows whom this device trusts and which hub it talks to. The stores call the
// hub through it and read the roster from it.
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Observation

/// Why a call of a store gave nothing.
struct CallFailure: Error {
    /// For the owner.
    let problem: HubProblem
    /// Set when the hub answered with an error of the contract.
    var refusal: HubRefusal?
    /// The app stopped the call, or the pairing it was for is gone. Nothing to show.
    var isMoot = false
    /// Whether an answer can have been lost: the hub may have handled the call.
    var mayHaveArrived = false
}

@MainActor
@Observable
final class HubLink {
    let configuration: SessionConfiguration
    let pace: Pace

    private(set) var pairing: StoredPairing?
    private(set) var roster: VerifiedRoster?
    private(set) var endpoint: HubEndpoint?
    var connection: Connection = .connecting
    /// What the hub says it takes. An older one refuses a whole decision for a scope or a list it does
    /// not know, so nothing counts until it says so.
    private var hubFeatures: HubInfo.Features?
    var hubTakesScope: Bool { hubFeatures?.scope ?? false }
    var hubTakesPartial: Bool { hubFeatures?.partial ?? false }
    var hubTakesUndo: Bool { hubFeatures?.undo ?? false }
    /// The app is in front. A decide key is used only then.
    var isForeground = false

    /// Called with every call that the hub answered with `device_revoked`.
    @ObservationIgnored var onRemovalReported: () -> Void = {}
    @ObservationIgnored private var endpoints: [HubEndpoint] = []
    /// Rises with every pairing, so an answer for an older one is dropped.
    @ObservationIgnored private var generation = 0

    init(_ configuration: SessionConfiguration, pace: Pace) {
        self.configuration = configuration
        self.pace = pace
    }

    var now: Date { configuration.now() }
    var isLive: Bool { pairing != nil && connection.allowsActions }
    var deviceID: String? { pairing?.trust.deviceID }

    /// This device on the owner's roster, with the keys it really has.
    var me: RosterDevice? {
        guard let pairing, let entry = roster?.roster.device(id: pairing.trust.deviceID),
            entry.authKey == pairing.keys.publicKeys.auth, entry.decideKey == pairing.keys.publicKeys.decide
        else { return nil }
        return entry
    }

    func deviceName(_ id: String?) -> String? {
        id.map { roster?.roster.device(id: $0)?.name ?? PlainLine.clean($0) }
    }

    // MARK: Pairing

    /// `false`: the stored roster is not the owner's, so the pairing cannot be used.
    func adopt(_ pairing: StoredPairing) -> Bool {
        let trust = pairing.trust
        guard let roster = try? Verifier.roster(trust.roster, pinnedOwner: trust.ownerKey, heldVersion: nil),
            roster.roster.version == trust.rosterVersion
        else { return false }
        generation += 1
        self.pairing = pairing
        self.roster = roster
        setEndpoints(trust.hubURLs)
        connection = .connecting
        hubFeatures = nil
        return true
    }

    func forget() {
        generation += 1
        pairing = nil
        roster = nil
        endpoints = []
        endpoint = nil
        connection = .connecting
        hubFeatures = nil
    }

    /// Takes a roster when the owner signed it and it is newer. Returns the one held before, `nil`
    /// when nothing changed.
    func accept(_ signed: SignedObject) async -> VerifiedRoster? {
        guard let pairing, let held = roster,
            let newer = try? Verifier.roster(
                signed, pinnedOwner: pairing.trust.ownerKey, heldVersion: held.roster.version)
        else { return nil }
        let old = pairing.trust
        let trust = PairingTrust(
            deviceID: old.deviceID, deviceName: old.deviceName, ownerKey: old.ownerKey, roster: signed,
            rosterVersion: newer.roster.version,
            hubURLs: Self.addresses(paired: old.hubURLs, roster: newer.roster, platform: configuration.platform))
        self.pairing = StoredPairing(keys: pairing.keys, trust: trust)
        roster = newer
        if trust.hubURLs != old.hubURLs { setEndpoints(trust.hubURLs) }
        // Not stored means fetched and checked again at the next start.
        try? await configuration.keyStore.updateTrust(trust)
        return held
    }

    /// Where to look for the hub, best first. The iPhone goes where the owner's roster says. The Mac
    /// keeps the address it paired with in front, because that is its own hub.
    static func addresses(paired: [String], roster: Roster, platform: DevicePlatform) -> [String] {
        let usable = roster.hub.urls.filter { (try? HubEndpoint.parse($0, platform: platform)) != nil }
        guard platform == .macos, let first = paired.first else { return usable.isEmpty ? paired : usable }
        return [first] + usable.filter { $0 != first }
    }

    // MARK: Address

    private func setEndpoints(_ addresses: [String]) {
        endpoints = addresses.compactMap { try? HubEndpoint.parse($0, platform: configuration.platform) }
        endpoint = endpoints.first
    }

    var hasOtherAddresses: Bool { endpoints.count > 1 }
    func useFirstAddress() { endpoint = endpoints.first }
    func useNextAddress() {
        guard let endpoint, let index = endpoints.firstIndex(of: endpoint) else { return useFirstAddress() }
        self.endpoint = endpoints[(index + 1) % endpoints.count]
    }

    /// The addresses other devices use, for a Mac that talks to its own hub locally.
    var remoteAddresses: [HubEndpoint] {
        (roster?.roster.hub.urls ?? []).compactMap {
            guard let endpoint = try? HubEndpoint.parse($0, platform: configuration.platform),
                case .https = endpoint
            else { return nil }
            return endpoint
        }
    }

    // MARK: Calls

    func client(_ endpoint: HubEndpoint, identity: HubIdentity?) -> any HubAPI {
        let now = configuration.now
        return HubClients.client(
            endpoint: endpoint, transport: configuration.transport?(endpoint), identity: identity,
            now: { UnixMs(now()) })
    }

    var api: (any HubAPI)? {
        guard let pairing, let endpoint else { return nil }
        return client(endpoint, identity: HubIdentity(deviceID: pairing.trust.deviceID, auth: pairing.keys.auth))
    }

    func call<T: Sendable>(
        _ work: @Sendable (any HubAPI) async throws -> T
    ) async throws(CallFailure) -> T {
        guard let api, let endpoint else {
            throw CallFailure(problem: .other("This device is not paired."), isMoot: true)
        }
        let generation = generation
        let result: Result<T, any Error>
        do { result = .success(try await work(api)) } catch { result = .failure(error) }
        guard generation == self.generation else {
            throw CallFailure(problem: .other("The pairing changed."), isMoot: true)
        }
        switch result {
        case .success(let value): return value
        case .failure(let error):
            let failure = failure(error, at: endpoint)
            if failure.problem == .deviceRevoked { onRemovalReported() }
            throw failure
        }
    }

    /// Asks the hub what it takes. Without an answer nothing changes.
    func askWhatItTakes() async {
        if let info = try? await call({ try await $0.info() }) { hubFeatures = info.features }
    }

    /// Whether the hub has to say first whether it takes what `request` offers.
    func mustAsk(about request: ApprovalRequest?) -> Bool {
        guard let request, let subject = request.subject else { return false }
        return request.holdMs != nil && !hubTakesUndo || subject.scopes != nil && !hubTakesScope || subject.partial != nil && !hubTakesPartial
    }

    func failure(_ error: any Error, at endpoint: HubEndpoint) -> CallFailure {
        guard let error = error as? HubError else {
            if error is CancellationError { return CallFailure(problem: .other("Stopped."), isMoot: true) }
            return CallFailure(problem: .other("This device could not sign the call (\(error))."))
        }
        if case .transport(.cancelled) = error { return CallFailure(problem: .other("Stopped."), isMoot: true) }
        let problem = Reachability.problem(
            for: error, endpoint: endpoint, hasTailnetAddress: Reachability.hasTailnetAddress(),
            deviceTime: UnixMs(now))
        guard case .refused(let refusal) = error else {
            return CallFailure(problem: problem ?? .other("\(error)"), mayHaveArrived: true)
        }
        let message = PlainLine.clean(refusal.message)
        return CallFailure(
            problem: problem ?? .other(message.isEmpty ? "The hub refused the call." : message), refusal: refusal)
    }

    /// Every page of a list, up to `most` entries: a hub that never ends does not fill the memory.
    func pages<Item: Sendable>(
        most: Int = 2000,
        _ page: @Sendable (any HubAPI, _ before: Int64?) async throws -> ([Item], next: Int64?)
    ) async throws(CallFailure) -> [Item] {
        var items: [Item] = []
        var before: Int64?
        var count = 0
        repeat {
            count += 1
            let from = before
            let (some, next) = try await call { try await page($0, from) }
            items += some
            // A page that does not go on is the last one.
            before = some.isEmpty || next == from ? nil : next
        } while before != nil && items.count < most && count < 50
        return items
    }
}

/// How a list stands, from the connection and from the last call.
struct ListProgress {
    var asOf: Date?
    var failure: HubProblem?

    @MainActor
    func state(_ link: HubLink) -> ListState {
        if case .unavailable(let problem, _) = link.connection { return .stale(asOf: asOf, problem) }
        if let failure { return .stale(asOf: asOf, failure) }
        return asOf.map { .loaded(asOf: $0) } ?? .loading
    }

    mutating func loaded(at time: Date) { self = ListProgress(asOf: time) }
    mutating func failed(_ failure: CallFailure) {
        if !failure.isMoot { self.failure = failure.problem }
    }
}

// The hub, its owner and its boxes in one state machine. The calls of the apps are in Calls.swift,
// what each scene holds is in Scenes.swift.
import ApprovalProtocol
import CryptoKit
import Foundation
import HubClient

enum FakeHubsImplementation {
    static func make(scene: FakeScene, now: UnixMs, holdMs: Int64) -> any FakeHubControlling {
        FakeHub(scene: scene, now: now, holdMs: holdMs)
    }
    static func serve(
        _ hub: any FakeHubControlling, port: UInt16, onReady: @Sendable (UInt16) async -> Void
    ) async throws {
        try await LoopbackServer.serve(hub.transport, port: port, onReady: onReady)
    }
}

/// A control call that makes no sense in the present state.
public enum FakeHubError: Error, Hashable, Sendable {
    case unknownPairing(String)
    /// No device has claimed the offer, or it was answered before.
    case nothingToAnswer(String)
    case unknownDevice(String)
    /// The boxes are `devbox`, `harbor` and `mac`.
    case unknownBox(String)
    /// Not there, or no longer pending.
    case notPending(String)
    /// A request can be resolved as approved, denied, expired or withdrawn.
    case notAResolution(RequestState)
}

/// A software key that signs whole objects. Made new for every hub and never stored.
struct FakeKey: Sendable {
    let publicKey: PublicKey
    private let signature: @Sendable (Data) -> Data

    static func ed25519() -> FakeKey {
        let key = Curve25519.Signing.PrivateKey()
        // Signing fails only without memory or randomness.
        return FakeKey(publicKey: PublicKey(key.publicKey)) { try! key.signature(for: $0) }
    }

    static func p256() -> FakeKey {
        let key = P256.Signing.PrivateKey()
        return FakeKey(publicKey: PublicKey(key.publicKey)) { try! key.signature(for: $0).rawRepresentation }
    }

    private init(publicKey: PublicKey, signature: @escaping @Sendable (Data) -> Data) {
        self.publicKey = publicKey
        self.signature = signature
    }

    func seal(_ body: Data, as domain: SigningDomain) -> SignedObject {
        SignedObject(
            bodyB64: Base64URL.encode(body), sig: Base64URL.encode(signature(domain.message(for: body))),
            key: publicKey)
    }

    func seal(_ body: some Encodable, as domain: SigningDomain) -> SignedObject {
        seal(try! ContractJSON.encoder().encode(body), as: domain)
    }
}

actor FakeHub: FakeHubControlling {
    struct Box {
        let name: String
        let kind: String
        let enforced: Bool
        let key = FakeKey.ed25519()
        /// How long until it next contacts the hub. `nil`: it answers at once.
        var delay: Duration?
        var lastSeen: UnixMs = 0
    }

    struct Pairing {
        let offer: PairingOffer
        var state: PairingState?  // `nil`: open
        var claim: PairingClaim?
    }

    struct Device {
        var entry: RosterDevice
        var onRoster = true
        var lastSeen: UnixMs?
        var lastDecision: UnixMs?
    }

    struct Request {
        var row: HubRequest
        let signed: SignedObject
        /// `nil` when the signed body is not a request.
        let body: ApprovalRequest?
        var decision: SignedObject?
        /// The decision its box holds, which does not count yet.
        var held: Held?
        /// The digests of those that were taken back. They never count again.
        var undone: Set<String> = []
    }

    struct Held {
        let signed: SignedObject
        let takenAt: UnixMs
        var until: UnixMs
    }

    /// A command as its box will see it.
    struct SentCommand {
        let body: Command
        let signed: SignedObject
        var status: CommandStatus
    }

    /// Something that happens by itself at a time of the fake's clock.
    enum Later {
        case boxDecides(request: String)
        case holdEnds(request: String)
        case boxObeys(command: String)
        case deviceJoins
        case orchestratorDecides(request: String)
    }

    /// What the `fake-hub` command prints.
    struct Notice: Sendable {
        let text: String
        /// A device claimed this offer and waits for the owner.
        var claimed: String?
    }

    static let maxSkewMs: Int64 = 600_000
    static let defaultAddress = "https://mac.example-tailnet.ts.net:8443"

    private let owner = FakeKey.ed25519()
    nonisolated var ownerKey: PublicKey { owner.publicKey }
    nonisolated var transport: any HubTransport { InProcessTransport(hub: self) }

    private let start: UnixMs
    private let started = ContinuousClock.now
    private var advanced = Duration.zero

    private(set) var scene: FakeScene
    /// For the requests of the scenes and of the `fake-hub` command. `nil`: boxes that do not hold.
    let holdMs: Int64?
    let hubID = FakeID.make("hub_", length: 8)

    /// The decide key of the owner's other approver, a Mac. It is on every roster and decides what
    /// "elsewhere" decided.
    let studio = FakeKey.p256()
    let studioID: String
    var boxes = [
        Box(name: "devbox", kind: "linux", enforced: true),
        Box(name: "harbor", kind: "linux", enforced: true, delay: .seconds(20)),
        Box(name: "mac", kind: "macos", enforced: false),
    ]
    var devices: [Device] = []
    var pairings: [String: Pairing] = [:]
    private var addresses: [String] = []
    private var rosterVersion = 6
    private(set) var roster = SignedObject(bodyB64: "", sig: "", key: PublicKey(""))

    /// The one counter of lists, activity and events.
    var seq: Int64 = 10_000
    /// What the event stream can replay: everything after `floor`.
    var changes: [HubChange] = []
    var floor: Int64 = 0

    var requests: [Request] = []
    var grants: [FakeGrant] = []
    var activity: [ActivityEvent] = []
    var commands: [String: SentCommand] = [:]
    var later: [(at: UnixMs, what: Later)] = []
    /// Each used nonce with the call it was for.
    var nonces: [String: Data] = [:]

    var receivedDecisions: [SignedObject] = []
    var receivedCommands: [SignedObject] = []
    private var failures: [(error: TransportError, afterHandling: Bool)] = []
    private var onNotice: (@Sendable (Notice) -> Void)?

    init(scene: FakeScene, now: UnixMs, holdMs: Int64 = 6000) {
        self.scene = scene
        self.holdMs = holdMs > 0 ? holdMs : nil
        start = now
        let (auth, decide) = (FakeKey.p256().publicKey, studio.publicKey)
        studioID = auth.deviceID!
        devices = [
            Device(
                entry: RosterDevice(
                    id: studioID, name: "studio", platform: .macos, authKey: auth,
                    decideKey: decide, kemKey: nil, presence: .biometry, tiers: [.word, .strong],
                    addedAt: now - .seconds(40 * 86_400)))
        ]
        // An actor's own methods cannot run in its initialiser; the first call sets the scene up.
        isSetUp = false
    }

    private var isSetUp: Bool

    /// Everything reads the state through a call that first runs this.
    func sweep() {
        if !isSetUp {
            isSetUp = true
            setUp()
        }
        let now = now
        while let index = later.indices.min(by: { later[$0].at < later[$1].at }), later[index].at <= now {
            run(later.remove(at: index).what)
        }
        for index in requests.indices
        where requests[index].row.state == .pending && requests[index].row.expiresAt <= now {
            settle(index, as: .expired, Resolution(decision: nil, decidedBy: .system, at: now))
        }
        for (id, pairing) in pairings
        where pairing.offer.isExpired(at: now) && (pairing.state == nil || pairing.state == .claimed) {
            pairings[id]?.state = .expired
        }
        for index in grants.indices where grants[index].state == .active && grants[index].endsAt <= now {
            grants[index].state = .expired
            grants[index].seq = emit(.grant, grants[index].box, grants[index].id, "expired")
        }
    }

    // MARK: Clock and events

    var now: UnixMs {
        let skew: Duration = scene == .clockSkew ? .seconds(47 * 60) : .zero
        return start + (ContinuousClock.now - started) + advanced + skew
    }

    /// Looks again and again until `check` has a value, the time is over or the caller is gone.
    /// The fake's own clock keeps moving meanwhile, so `advance` ends a wait.
    func wait<T: Sendable>(seconds: Int, _ check: () throws -> T?) async rethrows -> T? {
        let end = now + .seconds(seconds)
        while true {
            sweep()
            if let found = try check() { return found }
            if now >= end || Task.isCancelled { return nil }
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    @discardableResult
    func emit(_ topic: HubTopic, _ box: String?, _ id: String, _ state: String) -> Int64 {
        seq += 1
        changes.append(HubChange(seq: seq, topic: topic, box: box, id: id, state: state))
        return seq
    }

    func notice(_ text: String, claimed: String? = nil) { onNotice?(Notice(text: text, claimed: claimed)) }
    func onNotice(_ handler: @escaping @Sendable (Notice) -> Void) { onNotice = handler }

    // MARK: Control

    func enter(_ scene: FakeScene) {
        self.scene = scene
        isSetUp = true
        setUp()
    }

    private func setUp() {
        requests = []
        grants = []
        activity = []
        commands = [:]
        later = []
        receivedDecisions = []
        receivedCommands = []
        failures = []
        // The device a scene added leaves with the scene.
        devices.removeAll { $0.entry.name == Self.joiningDevice }
        for index in boxes.indices { boxes[index].lastSeen = now }
        issueRoster()
        fill()
        // Streams that were open get a `reset`: nothing from before the scene is left.
        seq += 1
        floor = seq
        changes = []
    }

    func advance(by duration: Duration) {
        sweep()
        advanced += duration
        sweep()
    }

    func failNextCalls(_ count: Int, with error: TransportError, afterHandling: Bool) {
        failures = Array(repeating: (error, afterHandling), count: count)
    }

    func nextFailure() -> (error: TransportError, afterHandling: Bool)? {
        failures.isEmpty ? nil : failures.removeFirst()
    }

    // MARK: Devices and roster

    func issueRoster() {
        rosterVersion += 1
        let now = now
        let body = Roster(
            version: rosterVersion, issuedAt: now, ownerKey: ownerKey,
            hub: Roster.Hub(urls: addresses.isEmpty ? [Self.defaultAddress] : addresses),
            boxes: boxes.map { RosterBox(name: $0.name, key: $0.key.publicKey, kind: $0.kind, enforced: $0.enforced) },
            devices: devices.filter(\.onRoster).map(\.entry))
        roster = owner.seal(body, as: .roster)
        emit(.roster, nil, "roster", String(rosterVersion))
    }

    func name(of device: String) -> String? { devices.first { $0.entry.id == device }?.entry.name }

    var currentRosterVersion: Int { rosterVersion }

    func openPairing(hub: String) -> PairingOffer {
        sweep()
        let offer = PairingOffer(
            id: FakeID.make("pr_"), secret: FakeID.random(32), ownerFingerprint: ownerKey.fingerprint!,
            expiresAt: now + .seconds(600), hub: hub)
        pairings[offer.id] = Pairing(offer: offer)
        return offer
    }

    private func claimed(_ id: String) throws -> PairingClaim {
        sweep()
        guard let pairing = pairings[id] else { throw FakeHubError.unknownPairing(id) }
        guard pairing.state == .claimed, let claim = pairing.claim else { throw FakeHubError.nothingToAnswer(id) }
        return claim
    }

    func confirmPairing(_ id: String, tiers: [Tier]) throws {
        let claim = try claimed(id)
        let deviceID = claim.authKey.deviceID!
        // A device of the same name is replaced (contract 5.3, step 5).
        for index in devices.indices where devices[index].entry.name == claim.name {
            devices[index].onRoster = false
        }
        devices.removeAll { $0.entry.id == deviceID }
        let isFirst = !devices.contains { $0.onRoster && $0.entry.id != studioID }
        devices.append(
            Device(
                entry: RosterDevice(
                    id: deviceID, name: claim.name, platform: claim.platform, authKey: claim.authKey,
                    decideKey: claim.decideKey, kemKey: claim.kemKey, presence: claim.presence, tiers: tiers,
                    addedAt: now)))
        // The roster names the address the newest device used: that one is known to work.
        let address = pairings[id]!.offer.hub
        addresses = [address] + addresses.filter { $0 != address }
        issueRoster()
        pairings[id]?.state = .confirmed
        log(
            .init(
                level: .attention, at: now, box: "mac", action: "device.added", decidedBy: .ownerKey,
                device: deviceID, title: "approver device \(claim.name) added"))
        // Whoever pairs into `new-device` still has to see the other device arrive.
        if scene == .newDevice, isFirst { later.append((now + .seconds(10), .deviceJoins)) }
    }

    func rejectPairing(_ id: String) throws {
        _ = try claimed(id)
        pairings[id]?.state = .rejected
    }

    func removeDevice(_ id: String) throws {
        sweep()
        guard let index = devices.firstIndex(where: { $0.entry.id == id && $0.onRoster }) else {
            throw FakeHubError.unknownDevice(id)
        }
        devices[index].onRoster = false
        issueRoster()
        log(
            .init(
                level: .attention, at: now, box: "mac", action: "device.removed", decidedBy: .ownerKey, device: id,
                title: "approver device \(devices[index].entry.name) removed"))
    }

    static let joiningDevice = "kitchen tablet"

    private func run(_ what: Later) {
        switch what {
        case .boxDecides(let id): boxDecides(id)
        case .holdEnds(let id): holdEnds(id)
        case .boxObeys(let id): boxObeys(id)
        case .deviceJoins: deviceJoins()
        case .orchestratorDecides(let id): try? orchestratorDecides(id, .approve, reason: Self.orchestratorsReason)
        }
    }

    func deviceJoins() {
        let auth = FakeKey.p256().publicKey
        devices.append(
            Device(
                entry: RosterDevice(
                    id: auth.deviceID!, name: Self.joiningDevice, platform: .ios, authKey: auth,
                    decideKey: FakeKey.p256().publicKey, kemKey: nil, presence: .passcode, tiers: [.word, .strong],
                    addedAt: now)))
        issueRoster()
        log(
            .init(
                level: .attention, at: now, box: "mac", action: "device.added", decidedBy: .ownerKey,
                device: auth.deviceID, title: "approver device \(Self.joiningDevice) added"))
    }

    // MARK: Requests

    /// Signs and hands in whatever the caller made, also what a real hub would refuse. A request
    /// with an id the hub has replaces it: that is how a request changes under an open screen.
    func addRequest(_ request: ApprovalRequest) throws -> HubRequest {
        sweep()
        guard let box = boxes.first(where: { $0.name == request.box }) else {
            throw FakeHubError.unknownBox(request.box)
        }
        let signed = box.key.seal(request, as: .request)
        let index = put(signed, row: HubRequest(request))
        log(asked(request))
        return view(requests[index], for: nil, signed: true)
    }

    /// Takes a signed object with the row the hub shows for it. The two need not agree.
    @discardableResult
    func put(_ signed: SignedObject, row: HubRequest) -> Int {
        requests.removeAll { $0.row.id == row.id }
        let body = signed.body.flatMap { try? ContractJSON.decoder().decode(ApprovalRequest.self, from: $0) }
        let seq = emit(.request, row.box, row.id, row.state.rawValue)
        requests.append(Request(row: row.with(seq: seq), signed: signed, body: body))
        return requests.count - 1
    }

    func resolve(_ requestID: String, as state: RequestState) throws {
        sweep()
        guard let index = requests.firstIndex(where: { $0.row.id == requestID && $0.row.state == .pending }) else {
            throw FakeHubError.notPending(requestID)
        }
        switch state {
        case .approved, .denied: decideOnStudio(index, state == .approved ? .approve : .deny, at: now)
        case .expired: settle(index, as: .expired, Resolution(decision: nil, decidedBy: .system, at: now))
        case .withdrawn: settle(index, as: .withdrawn, Resolution(decision: nil, decidedBy: .requester, at: now))
        default: throw FakeHubError.notAResolution(state)
        }
    }

    static let orchestratorsReason = "Part of the plan you agreed to this morning."

    func orchestratorDecides(_ requestID: String, _ verdict: DecisionVerdict, reason: String) throws {
        sweep()
        guard
            let index = requests.firstIndex(where: {
                $0.row.id == requestID && $0.row.state == .pending && $0.row.tier == .word
            })
        else { throw FakeHubError.notPending(requestID) }
        settle(
            index, as: verdict == .approve ? .approved : .denied,
            Resolution(decision: verdict, decidedBy: .orchestrator, at: now, note: reason, confirmedByBox: true))
    }

    /// The owner's other device decides, with a real signature.
    func decideOnStudio(_ index: Int, _ verdict: DecisionVerdict, at time: UnixMs, note: String? = nil) {
        let request = requests[index]
        let body = StudioDecision(
            request: request.row.id, requestDigest: RequestDigest(ofBody: request.signed.body ?? Data()),
            box: request.row.box, decision: verdict, device: studioID, decidedAt: time, note: note)
        let signed = studio.seal(body, as: .decision)
        requests[index].decision = signed
        settle(
            index, as: verdict == .approve ? .approved : .denied,
            Resolution(
                decision: verdict, decidedBy: .device, device: studioID, at: time, note: note, confirmedByBox: true,
                signed: signed))
    }

    /// The end of a request: its row, its grant, the feed and the stream.
    func settle(_ index: Int, as state: RequestState, _ resolution: Resolution, constraints: DecisionConstraints? = nil) {
        let request = requests[index]
        requests[index].row = request.row.with(
            seq: emit(.request, request.row.box, request.row.id, state.rawValue), state: state,
            resolution: .some(resolution))
        guard let body = request.body else { return }
        if state == .approved, let grant = FakeGrant(body, resolution: resolution, constraints: constraints) {
            add(grant)
        }
        log(resolved(body, as: state, resolution, in: constraints?.capabilities))
    }

    /// The box reads a submitted decision.
    private func boxDecides(_ id: String) {
        guard let index = requests.firstIndex(where: { $0.row.id == id && $0.row.state == .submitted }),
            let resolution = requests[index].row.resolution
        else { return }
        let row = requests[index].row
        seen(row.box)
        if scene == .submittedThenRefused {
            requests[index].row = row.with(
                seq: emit(.request, row.box, id, "pending"), state: .pending, resolution: .some(nil),
                lastRefusal: BoxRefusal(
                    code: "device", message: "\(row.box) does not know this device yet: its roster is older",
                    at: now, device: resolution.device))
            notice("\(row.box) refused the decision on \(id)")
            return
        }
        guard let ms = requests[index].body?.holdMs, let signed = requests[index].decision else { return apply(index) }
        guard requests[index].held?.signed != signed else { return }
        let until = now + .milliseconds(ms)
        requests[index].held = Held(signed: signed, takenAt: now, until: until)
        requests[index].row = row.with(seq: emit(.request, row.box, id, "submitted"))
        later.append((until, .holdEnds(request: id)))
        if let body = requests[index].body {
            log(about(body, .init(level: .routine, at: now, box: row.box, action: "approval.held", title: "answered")))
        }
    }

    /// Nobody took it back in time: now it counts.
    private func holdEnds(_ id: String) {
        guard let index = requests.firstIndex(where: { $0.row.id == id }), let held = requests[index].held,
            held.until <= now
        else { return }
        apply(index)
    }

    /// The decision counts.
    private func apply(_ index: Int) {
        guard let resolution = requests[index].row.resolution else { return }
        requests[index].held = nil
        let decision = requests[index].decision.flatMap(Self.read)
        settle(
            index, as: resolution.decision == .approve ? .approved : .denied,
            Resolution(
                decision: resolution.decision, decidedBy: .device, device: resolution.device, at: resolution.at,
                note: resolution.note, confirmedByBox: true, signed: requests[index].decision),
            constraints: decision?.constraints)
    }

    static func read(_ decision: SignedObject) -> Decision? {
        decision.body.flatMap { try? ContractJSON.decoder().decode(Decision.self, from: $0) }
    }

    /// Hands a decision or a command to its box, now or when the box next asks.
    func passOn(_ what: Later, to box: String) {
        let delay = scene == .submittedThenRefused ? .seconds(2) : boxes.first { $0.name == box }?.delay
        if let delay { later.append((now + delay, what)) } else { run(what) }
    }

    private func seen(_ box: String) {
        for index in boxes.indices where boxes[index].name == box { boxes[index].lastSeen = now }
    }

    // MARK: Grants

    func add(_ grant: FakeGrant) {
        var grant = grant
        grant.seq = emit(.grant, grant.box, grant.id, grant.state.rawValue)
        grants.append(grant)
    }

    /// The box does what a command says, once, and reports what became of it.
    private func boxObeys(_ id: String) {
        guard let command = commands[id]?.body else { return }
        seen(command.box)
        var state = CommandState.refused, message: String?
        if scene == .submittedThenRefused {
            message = "\(command.box) does not know this device yet: its roster is older"
        } else if let grant = command.grant {
            state = boxEnds(GrantRef(box: command.box, id: grant), command)
        } else if let about = command.about {
            (state, message) = boxChanges(about, command)
        }
        commands[id]?.status = CommandStatus(id: id, state: state, at: now, message: message)
        emit(.command, command.box, id, state.rawValue)
    }

    /// Takes a held decision back, or keeps a denial longer.
    private func boxChanges(_ about: DecisionRef, _ command: Command) -> (CommandState, String?) {
        guard let index = requests.firstIndex(where: { $0.row.id == about.request }) else {
            return (.refused, "\(about.box) has no such request")
        }
        let takesBack = command.command == Command.takesBack
        if scene == .undoTooLate, takesBack { apply(index) }
        let row = requests[index].row
        guard let held = requests[index].held else {
            let isFinal = row.state == .approved || row.state == .denied
            return isFinal ? (.expired, nil) : (.refused, "\(about.box) holds no answer to this request")
        }
        guard held.signed.body.map(DecisionRef.digest) == about.digest else {
            return (.refused, "\(about.box) holds another answer to this request")
        }
        guard takesBack else {
            let until = max(held.until, held.takenAt + .milliseconds(command.holdMs ?? 0))
            requests[index].held?.until = until
            requests[index].row = row.with(seq: emit(.request, row.box, row.id, "submitted"))
            later.append((until, .holdEnds(request: row.id)))
            return (.applied, nil)
        }
        requests[index].undone.insert(about.digest)
        (requests[index].held, requests[index].decision) = (nil, nil)
        requests[index].row = row.with(
            seq: emit(.request, row.box, row.id, "pending"), state: .pending, resolution: .some(nil))
        if let body = requests[index].body {
            log(
                self.about(
                    body,
                    .init(
                        level: .notable, at: now, box: row.box, action: "approval.undone", decidedBy: .device,
                        device: command.device, title: "answer taken back",
                        detail: name(of: command.device).map { "by \($0)" })))
        }
        return (.applied, nil)
    }

    private func boxEnds(_ ref: GrantRef, _ command: Command) -> CommandState {
        if !grants.contains(where: { $0.ref == ref && $0.state == .active }) { return .alreadyEnded }
        end(ref)
        let grant = grants.first { $0.ref == ref }!
        log(
            .init(
                level: .attention, at: now, box: ref.box, action: "grant.ended", grant: ref.id,
                tier: grant.tier, decidedBy: .device, device: command.device, job: grant.job,
                profile: grant.profile, requester: grant.requester, title: "\(grant.title) ended"))
        return .applied
    }

    /// Ends a grant and every grant made from it.
    private func end(_ ref: GrantRef) {
        guard let index = grants.firstIndex(where: { $0.ref == ref && $0.state == .active }) else { return }
        grants[index].state = .ended
        grants[index].seq = emit(.grant, ref.box, ref.id, "ended")
        for child in grants where child.box == ref.box && child.parent == ref.id { end(child.ref) }
    }

    // MARK: Activity

    func log(_ entry: ActivityEvent) {
        let level = entry.level.rawValue
        let seq = emit(.activity, entry.box, "", level)
        changes[changes.count - 1] = HubChange(
            seq: seq, topic: .activity, box: entry.box, id: String(seq), state: level)
        activity.append(entry.with(seq: seq))
    }

    func asked(_ request: ApprovalRequest) -> ActivityEvent {
        about(
            request, .init(level: .attention, at: request.createdAt, box: request.box, action: "grant.pending", title: "requested"))
    }

    private func resolved(_ request: ApprovalRequest, as state: RequestState, _ how: Resolution, in part: [String]? = nil)
        -> ActivityEvent
    {
        let by = how.device.flatMap(name)
        let left = request.prompt.capabilities.filter { !(part?.contains($0.capability) ?? true) }.map(\.capability)
        let detail = [by.map { "by \($0)" }, how.note, left.isEmpty ? nil : "refused: " + left.joined(separator: ", ")]
            .compactMap { $0 }.joined(separator: ": ")
        return about(
            request,
            .init(
                level: how.decision == nil ? .routine : how.decidedBy == .orchestrator ? .notable : .attention, at: how.at, box: request.box,
                action: "grant.\(state)", decidedBy: how.decidedBy, device: how.device,
                title: left.isEmpty ? state.rawValue : "approved in part",
                detail: detail.isEmpty ? nil : detail))
    }

    private func about(_ request: ApprovalRequest, _ entry: ActivityEvent) -> ActivityEvent {
        ActivityEvent(
            seq: 0, level: entry.level, at: entry.at, box: request.box, action: entry.action,
            grant: request.subject?.grant, request: request.id, tier: request.tier, decidedBy: entry.decidedBy,
            device: entry.device, job: request.requester.job, profile: request.subject?.profile,
            requester: request.requester.role, title: "\(request.title) \(entry.title)", detail: entry.detail)
    }
}

/// A decision body. `Decision` itself is built only from a request the app checked.
struct StudioDecision: Encodable {
    let v = 1
    let request: String
    let requestDigest: RequestDigest
    let box: String
    let decision: DecisionVerdict
    let device: String
    let decidedAt: UnixMs
    let note: String?
}

struct FakeGrant {
    let box: String
    let id: String
    var seq: Int64 = 0
    var state = GrantState.active
    let tier: Tier
    let title: String
    var explanation: Explanation?
    let job: String?
    var harness: String? = "claude-code"
    let profile: String?
    var repos: [String] = []
    var requester = RequesterRole.job
    var parent: String?
    let decidedBy: DecidedBy
    var device: String?
    let capabilities: [RequestedCapability]
    let createdAt: UnixMs
    let issuedAt: UnixMs
    var lastUsedAt: UnixMs?
    let idleTtlMs: Int64
    let maxTtlMs: Int64
    var scope: GrantScope?
    var command: [String]?
    var mode = "user"
    var refused: [RequestedCapability] = []
    var decidedAt: UnixMs?

    var ref: GrantRef { GrantRef(box: box, id: id) }
    var idleExpiresAt: UnixMs { (lastUsedAt ?? issuedAt) + .milliseconds(idleTtlMs) }
    var maxExpiresAt: UnixMs { issuedAt + .milliseconds(maxTtlMs) }
    var endsAt: UnixMs { min(idleExpiresAt, maxExpiresAt) }
}

extension FakeGrant {
    /// What a box makes from an approved request. `nil` for a request without a grant.
    init?(_ request: ApprovalRequest, resolution: Resolution, constraints: DecisionConstraints?) {
        guard let subject = request.subject else { return nil }
        // No scope where scopes are offered counts as one run.
        let scope = subject.scopes == nil ? nil : constraints?.scope ?? .once
        var limits = [constraints?.maxTtlMs ?? subject.maxTtlMs]
        if scope == .once, let once = subject.onceTtlMs { limits.append(once) }
        let list = constraints?.capabilities
        let isAllowed = { (one: RequestedCapability) in list?.contains(one.capability) ?? true }
        let capabilities = request.prompt.capabilities.filter(isAllowed)
        let refused = request.prompt.capabilities.filter { !isAllowed($0) }
        // GitHub cannot narrow the user token, so the box takes its App's (contract 4.2).
        let lostGitHub = refused.contains { $0.capability.hasPrefix("github:") }
        let repos = subject.repos.filter { repo in
            !lostGitHub || capabilities.contains { $0.capability.hasPrefix("github:\(repo)#") }
        }
        self.init(
            box: request.box, id: subject.grant, tier: request.tier, title: request.title,
            explanation: request.prompt.explanation, job: request.requester.job, harness: request.requester.harness,
            profile: subject.profile, repos: repos, requester: request.requester.role,
            parent: request.requester.parentGrant, decidedBy: resolution.decidedBy, device: resolution.device,
            capabilities: capabilities, createdAt: request.createdAt, issuedAt: resolution.at,
            idleTtlMs: subject.idleTtlMs, maxTtlMs: limits.min()!, scope: scope,
            command: subject.command, mode: lostGitHub ? "app-bot" : subject.mode, refused: refused,
            decidedAt: resolution.at)
    }
}

extension ActivityEvent {
    /// Without a `seq`: `FakeHub.log` gives it one.
    init(
        level: ActivityLevel, at: UnixMs, box: String, action: String, grant: String? = nil, tier: Tier? = nil,
        decidedBy: DecidedBy? = nil, device: String? = nil, job: String? = nil, profile: String? = nil,
        requester: RequesterRole? = nil, title: String, detail: String? = nil
    ) {
        self.init(
            seq: 0, level: level, at: at, box: box, action: action, grant: grant, request: nil, tier: tier,
            decidedBy: decidedBy, device: device, job: job, profile: profile, requester: requester, title: title,
            detail: detail)
    }

    func with(seq: Int64) -> ActivityEvent {
        ActivityEvent(
            seq: seq, level: level, at: at, box: box, action: action, grant: grant, request: request, tier: tier,
            decidedBy: decidedBy, device: device, job: job, profile: profile, requester: requester, title: title,
            detail: detail)
    }
}

extension HubRequest {
    /// The row an honest hub makes from a request body.
    init(_ body: ApprovalRequest) {
        let r = body.requester
        self.init(
            id: body.id, seq: 0, box: body.box, kind: body.kind, tier: body.tier, severity: body.prompt.severity,
            title: body.title,
            requester: Requester(role: r.role, job: r.job, harness: r.harness, parentGrant: r.parentGrant),
            state: .pending, createdAt: body.createdAt, expiresAt: body.expiresAt, decidable: true)
    }

    /// A copy. The double optionals tell "leave it" from "clear it".
    func with(
        seq: Int64? = nil, state: RequestState? = nil, decidable: Bool? = nil, resolution: Resolution?? = nil,
        lastRefusal: BoxRefusal? = nil, signed: SignedObject? = nil
    ) -> HubRequest {
        HubRequest(
            id: id, seq: seq ?? self.seq, box: box, kind: kind, tier: tier, severity: severity, title: title,
            requester: requester, state: state ?? self.state, createdAt: createdAt, expiresAt: expiresAt,
            decidable: decidable ?? self.decidable, resolution: resolution ?? self.resolution,
            lastRefusal: lastRefusal ?? self.lastRefusal, signed: signed ?? self.signed)
    }
}

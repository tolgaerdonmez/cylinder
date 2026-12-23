import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing

@testable import ApproverCore

/// Every suite of this module, one test after the other: they wait for real time, and a busy machine
/// would make a second look like nothing.
@Suite(.serialized) enum CoreTests {}

/// Waits until `check` holds. The stores work in tasks of their own.
@MainActor
func until(
    _ what: String, within limit: Duration = .seconds(20), at location: SourceLocation = #_sourceLocation,
    _ check: () async -> Bool
) async {
    let end = ContinuousClock.now + limit
    while await !check() {
        guard .now < end else {
            Issue.record("waited in vain until \(what)", sourceLocation: location)
            return
        }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

extension Pace {
    static let fast = Pace(
        settle: .milliseconds(20), grace: .milliseconds(60), retry: { _ in .milliseconds(20) },
        gather: .milliseconds(5), gatherReports: .milliseconds(10), pairing: .milliseconds(5),
        phoneAccess: .milliseconds(50), phoneAccessAgain: .milliseconds(5))
}

/// The device's clock. It starts with the hub's and can be moved with it.
final class Clock: Sendable {
    static let start: UnixMs = 1_797_175_400_000
    private let begin = ContinuousClock.now
    private let ahead = Mutex(Duration.zero)

    func advance(by duration: Duration) { ahead.withLock { $0 += duration } }
    var now: Date {
        let passed = ContinuousClock.now - begin + ahead.withLock { $0 }
        return Self.start.date.addingTimeInterval(passed / .seconds(1))
    }
}

/// The owner in front of the presence prompt.
final class Prompts: Sendable {
    typealias Step = @Sendable () async throws(KeyError) -> Void
    private let state = Mutex<(reasons: [String], step: Step)>(([], { () async throws(KeyError) in }))

    var reasons: [String] { state.withLock { $0.reasons } }
    /// What the next prompts do.
    func answer(_ step: @escaping Step) { state.withLock { $0.step = step } }
    func forget() { state.withLock { $0.reasons = [] } }

    func show(_ prompt: PresencePrompt) async throws(KeyError) {
        let step = state.withLock { state in
            state.reasons.append(prompt.reason)
            return state.step
        }
        try await step()
    }
}

/// The network between the app and the hub: counts the calls, and can lose or change them.
final class Wire: HubTransport {
    typealias Handler =
        @Sendable (TransportRequest, any HubTransport) async throws(TransportError) -> TransportResponse?
    private struct State {
        var calls: [String] = []
        var handler: Handler?
        var isCut: TransportError?
        var streams: [Task<Void, Never>] = []
    }
    private let hub: any HubTransport
    private let state = Mutex(State())

    init(_ hub: any HubTransport) { self.hub = hub }

    /// `GET /v1/requests` …, without the query.
    var calls: [String] { state.withLock { $0.calls } }
    func forget() { state.withLock { $0.calls = [] } }
    /// Answers or fails a call instead of the hub. `nil`: the hub answers.
    func handle(_ handler: Handler?) { state.withLock { $0.handler = handler } }
    /// Every call fails and open streams break. `nil`: works again.
    func cut(_ error: TransportError?) {
        let streams = state.withLock { state in
            state.isCut = error
            defer { state.streams = [] }
            return error == nil ? [] : state.streams
        }
        for stream in streams { stream.cancel() }
    }

    private func note(_ request: TransportRequest) throws(TransportError) -> Handler? {
        let result = state.withLock { state -> Result<Handler?, TransportError> in
            state.calls.append("\(request.method) \(request.path.prefix { $0 != "?" })")
            return state.isCut.map { .failure($0) } ?? .success(state.handler)
        }
        return try result.get()
    }

    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse {
        if let handler = try note(request), let answer = try await handler(request, hub) { return answer }
        return try await hub.send(request)
    }

    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream {
        if let handler = try note(request), let answer = try await handler(request, hub) {
            let (body, output) = AsyncThrowingStream<Data, any Error>.makeStream()
            output.yield(answer.body)
            output.finish()
            return TransportStream(status: answer.status, headers: answer.headers, body: body)
        }
        let stream = try await hub.stream(request)
        let (body, output) = AsyncThrowingStream<Data, any Error>.makeStream()
        let task = Task {
            do { for try await chunk in stream.body { output.yield(chunk) } } catch {}
            output.finish(throwing: Task.isCancelled ? TransportError.connectionLost : nil)
        }
        output.onTermination = { _ in task.cancel() }
        state.withLock { $0.streams.append(task) }
        return TransportStream(status: stream.status, headers: stream.headers, body: body)
    }
}

extension TransportResponse {
    static func json(_ value: some Encodable, status: Int = 200) -> TransportResponse {
        TransportResponse(
            status: status, headers: ["Content-Type": "application/json"],
            body: try! ContractJSON.encoder().encode(value))
    }

    static func refusal(_ status: Int, _ code: HubErrorCode, _ message: String = "no") -> TransportResponse {
        TransportResponse(
            status: status,
            body: Data(#"{"error":{"code":"\#(code.rawValue)","message":"\#(message)","retry_after_ms":null}}"#.utf8))
    }

    func decoded<T: Decodable>(_ type: T.Type = T.self) throws -> T {
        try ContractJSON.decoder().decode(T.self, from: body)
    }
}

/// Keeps what the app would show in the notification centre.
final class Notifier: NotificationDelivery {
    private struct State {
        var shown: [String: OwnerNotification] = [:]
        var posts: [OwnerNotification] = []
        var removed: Set<String> = []
        var badge = 0
        var isAllowed: Bool?
    }
    private let state = Mutex(State())
    var shown: [String: OwnerNotification] { state.withLock { $0.shown } }
    var posts: [OwnerNotification] { state.withLock { $0.posts } }
    var removed: Set<String> { state.withLock { $0.removed } }
    var badge: Int { state.withLock { $0.badge } }
    func allows(_ isAllowed: Bool) { state.withLock { $0.isAllowed = isAllowed } }

    func isAllowed() async -> Bool? { state.withLock { $0.isAllowed } }

    func deliver(_ changes: NotificationChanges) async {
        state.withLock { state in
            for id in changes.remove { state.shown[id] = nil }
            for post in changes.post { state.shown[post.id] = post }
            state.posts += changes.post
            state.removed.formUnion(changes.remove)
            state.badge = changes.badge
        }
    }
}

/// Transports for other addresses than the hub's.
final class OtherAddresses: Sendable {
    private let transports = Mutex<[String: any HubTransport]>([:])
    subscript(address: String) -> (any HubTransport)? {
        get { transports.withLock { $0[address] } }
        set { transports.withLock { $0[address] = newValue } }
    }
}

/// A session with a fake hub, software keys and a temporary folder.
@MainActor
final class Rig {
    static let tailnet = "https://mac.example-tailnet.ts.net:8443"

    let hub: any FakeHubControlling
    let wire: Wire
    let clock = Clock()
    let prompts = Prompts()
    let notifier = Notifier()
    let keys: any KeyStore
    let folder = FileManager.default.temporaryDirectory.appending(path: "approver-core-\(UUID().uuidString)")
    let platform: DevicePlatform
    let push: PushConfiguration?
    let lockWatch: PlayedLock?
    var session: Session
    let others = OtherAddresses()

    init(
        _ scene: FakeScene = .quiet, platform: DevicePlatform = .ios, push: PushConfiguration? = nil,
        keys: (any KeyStore)? = nil, lockWatch: PlayedLock? = nil
    ) {
        hub = FakeHubs.make(scene: scene, now: Clock.start)
        wire = Wire(hub.transport)
        let prompts = prompts
        let clock = clock
        let start = (ContinuousClock.now, clock.now)
        self.keys =
            keys
            ?? KeyStores.inMemory(
                platform: platform,
                onPresence: { (prompt) async throws(KeyError) in try await prompts.show(prompt) },
                uptime: { start.0.advanced(by: .seconds(clock.now.timeIntervalSince(start.1))) })
        self.lockWatch = lockWatch
        self.platform = platform
        self.push = push
        session = Session(
            SessionConfiguration(deviceModel: "", cacheDirectory: folder, keyStore: self.keys), pace: .fast)
        session = newSession()
    }

    deinit { try? FileManager.default.removeItem(at: folder) }

    var configuration: SessionConfiguration {
        let (wire, clock, others) = (wire, clock, others)
        return SessionConfiguration(
            platform: platform, deviceModel: "test1,1", cacheDirectory: folder, keyStore: keys, notifier: notifier,
            push: push, lockWatch: lockWatch, transport: { others[$0.description] ?? wire }, now: { clock.now })
    }

    /// The app is started again: same keys and files.
    func newSession() -> Session { Session(configuration, pace: .fast) }

    func advance(by duration: Duration) async {
        clock.advance(by: duration)
        await hub.advance(by: duration)
    }

    // MARK: Steps

    @discardableResult
    func pair(
        hub address: String = Rig.tailnet, tiers: [Tier] = [.word, .strong], presence: DevicePresence = .biometry
    ) async throws -> PairingOffer {
        await session.start()
        let offer = await hub.openPairing(hub: address)
        await session.pairing.open(link: offer.link, source: .scanned)
        let session = session
        let accept = Task { await session.pairing.accept(deviceName: "phone", presence: presence) }
        await until("the claim is there") {
            if case .keyCheck = session.pairing.phase { true } else { false }
        }
        try await hub.confirmPairing(offer.id, tiers: tiers)
        await accept.value
        try #require(session.pairing.phase == .paired)
        prompts.forget()
        return offer
    }

    /// Paired, in front and with every list loaded.
    static func live(
        _ scene: FakeScene, platform: DevicePlatform = .ios, address: String = Rig.tailnet,
        tiers: [Tier] = [.word, .strong], lockWatch: PlayedLock? = nil
    ) async throws -> Rig {
        let rig = Rig(scene, platform: platform, lockWatch: lockWatch)
        try await rig.pair(hub: address, tiers: tiers)
        await rig.goLive()
        return rig
    }

    func goLive() async {
        session.setForeground(true)
        let session = session
        await until("the session is live") {
            session.connection == .live && session.pendingStore.isLoaded && session.activityStore.asOf != nil
                && session.grantsStore.asOf != nil
        }
    }

    /// `holdMs`: its box holds an answer for so long. `nil`: it counts at once.
    func request(
        _ sample: SampleRequest, id: String = FakeID.make("ar_"), box: String? = nil, holdMs: Int64? = nil
    ) -> ApprovalRequest {
        sample.request(id: id, box: box, now: UnixMs(clock.now), holdMs: holdMs)
    }

    /// Hands in a request and opens its screen, past the first second.
    func open(_ request: ApprovalRequest) async throws -> DecisionFlow {
        _ = try await hub.addRequest(request)
        return try await open(request.id)
    }

    func open(_ id: String) async throws -> DecisionFlow {
        let flow = try #require(session.decision(for: id) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("the request is loaded") { flow.request != nil && flow.phase == .open }
        await until("the first second is over") { flow.isSettled }
        return flow
    }

    /// The id of the waiting request with this signed title.
    func id(titled title: String) throws -> String {
        try #require(session.pending.requests.first { $0.content?.title == title }?.id)
    }

    var decisions: [SignedObject] { get async { await hub.receivedDecisions } }
}

extension DecisionFlow {
    func tickAll() {
        guard let request else { return }
        for capability in request.tickable { confirm(capability, true, of: request) }
    }

    /// Everything a careful owner does.
    func tickAndApprove(_ options: ApprovalOptions = ApprovalOptions()) async throws {
        tickAll()
        #expect(readiness == .ready)
        // As a screen does: it hands back what it shows as refused.
        var options = options
        options.refused = answer.refused
        await approve(try #require(request), options)
    }
}

extension SignedObject {
    /// The body as plain JSON.
    var fields: [String: Any] {
        (try? JSONSerialization.jsonObject(with: body ?? Data())) as? [String: Any] ?? [:]
    }
}

/// The phone's lock, as an app reports it.
@MainActor
final class PlayedLock: LockWatching {
    var onLock: () -> Void = {}
    /// The system gives no time in the background.
    var isBlind = false
    private(set) var isWatching = false
    nonisolated init() {}
    func appLeft() { if isBlind { onLock() } else { isWatching = true } }
    func appIsBack() { isWatching = false }
}

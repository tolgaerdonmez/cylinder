import ApprovalProtocol
import Foundation
import Synchronization

/// The times of the event stream. Tests set their own.
struct StreamPace: Sendable {
    /// The hub pings every 20 seconds, so this long without a byte means that nobody is there.
    var silence: Duration = .seconds(50)
    /// The pause before try number `n`, counted from 0 since a connection last held.
    var pause: @Sendable (_ n: Int) -> Duration = { .seconds(min(30, 1 << min($0, 5))) }
    /// The most a hub can ask us to wait.
    var longestPause: Duration = .seconds(300)
}

extension HubClient {
    func updates(after seq: Int64?) -> AsyncStream<HubUpdate> {
        AsyncStream { continuation in
            let follower = EventFollower(client: self, seq: seq) { continuation.yield($0) }
            let task = Task {
                await follower.run()
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

/// Follows the stream across reconnects. Knows the last change it passed on, so each change is
/// passed on once.
private final class EventFollower: Sendable {
    private struct State {
        /// The last change passed on. `nil` until the first one, when the caller named none.
        var seq: Int64?
        var failures = 0
        var wasConnected = false
        /// Pings on this connection.
        var pings = 0
        var lastByte = ContinuousClock.now
    }

    private let client: HubClient
    private let yield: @Sendable (HubUpdate) -> Void
    private let state: Mutex<State>

    init(client: HubClient, seq: Int64?, yield: @escaping @Sendable (HubUpdate) -> Void) {
        self.client = client
        self.yield = yield
        state = Mutex(State(seq: seq))
    }

    func run() async {
        while !Task.isCancelled {
            let error = await connect()
            guard !Task.isCancelled else { return }
            let pause = pause(after: error)
            yield(.disconnected(error, retryIn: pause))
            // This clock runs on while the device sleeps, so a wake-up does not add a wait.
            guard let pause, (try? await Task.sleep(for: pause, clock: .continuous)) != nil else { return }
        }
    }

    /// One connection, from the call to its end. A stream always ends with an error.
    private func connect() async -> HubError {
        do {
            var headers = ["Accept": "text/event-stream"]
            if let seq = state.withLock({ $0.seq }) { headers["Last-Event-ID"] = String(seq) }
            let request = try await client.signed(
                TransportRequest(method: "GET", path: "/v1/events", headers: headers), at: client.now())
            let stream = try await client.transport.stream(request)
            guard stream.status == 200 else {
                return await client.error(status: stream.status, try await limited { try await stream.collectBody() })
            }
            guard stream.header("content-type")?.lowercased().hasPrefix("text/event-stream") == true else {
                return .unreadable("the events are not an event stream")
            }
            let missedUnknown = state.withLock { state in
                defer { state.wasConnected = true }
                state.lastByte = .now
                state.pings = 0
                return state.wasConnected && state.seq == nil
            }
            yield(.connected)
            // Without a number there is no place to resume from, and something may have happened.
            if missedUnknown { yield(.reset) }
            try await limited { try await self.read(stream) }
            return .transport(.connectionLost)
        } catch let error as HubError {
            return error
        } catch let error as TransportError {
            return .transport(error)
        } catch is ServerSentEventParser.TooLong {
            return .unreadable("an event is too long")
        } catch {
            // The key could not sign, for example before the first unlock of the device.
            return .transport(.other("could not sign the call: \(error)"))
        }
    }

    private func read(_ stream: TransportStream) async throws {
        var parser = ServerSentEventParser()
        for try await chunk in stream.body {
            state.withLock { $0.lastByte = .now }
            for event in try parser.feed(chunk) { handle(event) }
        }
    }

    private func handle(_ event: ServerSentEvent) {
        let id = event.id.flatMap { Int64($0) }
        let update: HubUpdate? = state.withLock { state in
            // The hub pings as soon as it opens a stream. That alone does not show that it lasts.
            if event.name == "ping" { state.pings += 1 }
            if event.name != "ping" || state.pings > 1 { state.failures = 0 }
            switch event.name {
            case "change":
                guard
                    let change = try? ContractJSON.decoder().decode(HubChange.self, from: Data(event.data.utf8))
                else {
                    // Something changed and we cannot tell what. Go past it, or it comes again.
                    if let id { state.seq = max(id, state.seq ?? id) }
                    return .reset
                }
                if let seq = state.seq, change.seq <= seq { return nil }
                state.seq = change.seq
                return .change(change)
            case "reset":
                // The numbers may start again lower: the hub has a new database.
                state.seq = id
                return .reset
            default:
                return nil
            }
        }
        if let update { yield(update) }
    }

    /// Runs `work` and ends it when no byte came for too long.
    private func limited<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) async throws -> T {
        let silence = client.pace.silence
        state.withLock { $0.lastByte = .now }
        return try await withThrowingTaskGroup(of: T.self) { group in
            defer { group.cancelAll() }
            group.addTask { try await work() }
            group.addTask {
                while true {
                    let end = self.state.withLock { $0.lastByte } + silence
                    guard end > .now else { throw TransportError.timedOut }
                    try await Task.sleep(until: end, clock: .continuous)
                }
            }
            guard let first = try await group.next() else { throw TransportError.cancelled }
            return first
        }
    }

    /// `nil` when trying again cannot help.
    private func pause(after error: HubError) -> Duration? {
        if [.deviceRevoked, .unsupportedVersion, .clockSkew].contains(error.code) { return nil }
        let failures = state.withLock { state in
            defer { state.failures += 1 }
            return state.failures
        }
        let pause = client.pace.pause(failures)
        guard case .refused(let refusal) = error, let asked = refusal.retryAfterMs else { return pause }
        return max(pause, min(.milliseconds(asked), client.pace.longestPause))
    }
}

extension TransportStream {
    func header(_ name: String) -> String? {
        headers.first { $0.key.caseInsensitiveCompare(name) == .orderedSame }?.value
    }
}

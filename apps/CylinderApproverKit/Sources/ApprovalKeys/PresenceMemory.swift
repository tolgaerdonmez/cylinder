// A Face ID that counts for the next approvals too, on an iPhone only. What is kept is the system's own
// proof: the context the chip accepted. Once it is thrown away, the decide key cannot sign without a new
// Face ID, whatever a clock or a flag in this program says.
import Foundation
import Synchronization

/// What a presence prompt leaves behind when the owner said yes.
protocol PresenceEvidence: Sendable {
    /// Ends it for good. A signature that still uses it fails.
    func cancel()
}

/// The remembered Face ID of one device's decide key. `DeviceKeys.presenceMemory` is `nil` on a Mac:
/// programs there could click for the owner while no finger is asked for.
public final class PresenceMemory: Sendable {
    /// Counted from the Face ID. Later signatures do not extend it.
    public static let longest: Duration = .seconds(300)

    private struct State {
        var kept: (evidence: any PresenceEvidence, end: ContinuousClock.Instant)?
        /// Rises whenever the memory is emptied, so a prompt that was up at that moment starts none.
        var generation = 0
    }
    private let state = Mutex(State())
    private let now: @Sendable () -> ContinuousClock.Instant

    /// The clock also runs while the phone sleeps, and nobody can set it.
    init(now: @escaping @Sendable () -> ContinuousClock.Instant = { .now }) { self.now = now }
    deinit { forget() }

    /// How long approvals still need no Face ID. `nil`: the next one asks.
    public var remaining: Duration? {
        expire()
        return state.withLock { state in state.kept.map { now().duration(to: $0.end) } }
    }

    /// The next approval asks again. Also takes a signature back that is being made right now.
    public func forget() {
        let old = state.withLock { state in
            defer { state.kept = nil }
            state.generation += 1
            return state.kept?.evidence
        }
        old?.cancel()
    }

    // MARK: For the signers

    var evidence: (any PresenceEvidence)? {
        expire()
        return state.withLock { $0.kept?.evidence }
    }

    var generation: Int { state.withLock { $0.generation } }

    /// Starts the five minutes, unless the memory was emptied since `generation`.
    func keep(_ evidence: any PresenceEvidence, since generation: Int) {
        let end = now().advanced(by: Self.longest)
        let unwanted: (any PresenceEvidence)? = state.withLock { state in
            guard state.generation == generation else { return evidence }
            defer { state.kept = (evidence, end) }
            return state.kept?.evidence
        }
        unwanted?.cancel()
        // Nobody may look for a while, and the evidence must not outlive its time.
        Task { [weak self] in
            try? await Task.sleep(for: Self.longest, clock: .continuous)
            self?.expire()
        }
    }

    private func expire() {
        let isOver = state.withLock { state in state.kept.map { $0.end <= now() } ?? false }
        if isOver { forget() }
    }
}

import Foundation

/// The waits of the session. Tests set shorter ones.
struct Pace: Sendable {
    /// How long a request has to be on screen before approve works.
    var settle: Duration = .seconds(1)
    /// How long the connection may be gone before the app says so. Most breaks are over by then.
    var grace: Duration = .seconds(4)
    /// The pause before the next address or the next try, counted from 0.
    var retry: @Sendable (_ n: Int) -> Duration = { .seconds(min(30, 1 << min($0, 5))) }
    /// Changes of one list that arrive within this time cost one call.
    var gather: Duration = .milliseconds(200)
    /// The same for the lists that change with every automatic grant.
    var gatherReports: Duration = .seconds(2)
    /// The pause between two questions whether the owner answered a pairing.
    var pairing: Duration = .seconds(1)
    /// How often the Mac calls its hub through the tailnet, and how soon again before it complains.
    var phoneAccess: Duration = .seconds(300)
    var phoneAccessAgain: Duration = .seconds(20)
}

/// Runs one piece of work at a time. Whoever asks while it runs gets the run after it, which sees
/// everything that happened before the question; many who ask share that run.
@MainActor
final class Refresher {
    private let work: () async -> Void
    private var current: Task<Void, Never>?
    private var queued: Task<Void, Never>?
    private var gathering: Task<Void, Never>?

    init(_ work: @escaping () async -> Void) { self.work = work }

    /// Returns when a run that began after this call is over.
    func run() async {
        if let queued { return await queued.value }
        let before = current
        let task = Task {
            if let before {
                await before.value
                current = queued
                queued = nil
            }
            await work()
            if queued == nil { current = nil }
        }
        if before == nil { current = task } else { queued = task }
        await task.value
    }

    /// Runs soon, once for all calls until then.
    func runSoon(after delay: Duration) {
        guard gathering == nil else { return }
        gathering = Task {
            try? await Task.sleep(for: delay)
            gathering = nil
            await run()
        }
    }
}

extension Duration {
    var milliseconds: Int64 { components.seconds * 1000 + components.attoseconds / 1_000_000_000_000_000 }
}

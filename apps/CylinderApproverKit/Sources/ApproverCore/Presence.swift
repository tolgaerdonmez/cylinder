// The Face ID that counts for several approvals, as the screens see it. The proof itself is in
// `PresenceMemory`; this decides when it goes, and says whether the next yes asks.
import ApprovalKeys
import ApprovalProtocol
import Foundation
import Observation

@MainActor
@Observable
final class RememberedPresence: PresenceProviding {
    private(set) var rememberedUntil: Date?
    private(set) var canRemember = false

    @ObservationIgnored private let watch: (any LockWatching)?
    @ObservationIgnored private let now: @Sendable () -> Date
    @ObservationIgnored private var memory: PresenceMemory?
    @ObservationIgnored private var ending: Task<Void, Never>?
    /// What was left of the five minutes when the app went to the background.
    @ObservationIgnored private var remainingWhenLeft: Duration?

    /// iOS lets an app run on for about half a minute. After longer than this it has slept, and nobody
    /// watched the lock.
    static let longestWatch: Duration = .seconds(40)

    init(_ watch: (any LockWatching)?, now: @escaping @Sendable () -> Date) {
        self.watch = watch
        self.now = now
        watch?.onLock = { [weak self] in self?.forget() }
    }

    /// The keys of the pairing, `nil` without one.
    func use(_ keys: (any DeviceKeys)?) {
        forget()
        memory = watch == nil ? nil : keys?.presenceMemory
        canRemember = memory != nil
    }

    func forget() {
        memory?.forget()
        refresh()
    }

    /// The signer of one approval. When the screen says that it asks, it asks.
    func signer(_ keys: any DeviceKeys, _ prompt: PresencePrompt) -> any MessageSigner {
        if willAsk { memory?.forget() }
        return keys.decide(prompt: prompt, isRemembered: memory != nil)
    }

    /// After a signature, and when the time is over.
    func refresh() {
        ending?.cancel()
        guard let left = memory?.remaining else {
            rememberedUntil = nil
            return
        }
        // Later signatures do not move it.
        if rememberedUntil == nil { rememberedUntil = now().addingTimeInterval(left / .seconds(1)) }
        ending = Task { [weak self] in
            guard (try? await Task.sleep(for: left, clock: .continuous)) != nil else { return }
            self?.refresh()
        }
    }

    func foregroundChanged(_ isForeground: Bool) {
        guard let watch, let memory else { return }
        let left = memory.remaining
        if isForeground {
            watch.appIsBack()
            if let before = remainingWhenLeft, let left, before - left > Self.longestWatch { forget() }
            remainingWhenLeft = nil
        } else if let left {
            remainingWhenLeft = left
            watch.appLeft()
        }
        refresh()
    }
}

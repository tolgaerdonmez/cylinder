import ApproverCore
import UIKit

/// Tells the session when the iPhone locks, so that a remembered Face ID ends with it. iOS says so about
/// ten seconds after the lock, and only to an app that is awake: this one stays awake for as long as iOS
/// allows, about half a minute, and after that takes it for locked.
///
/// While a Face ID is remembered the deck asks for more than a tap (`PresenceProviding.willAsk`).
@MainActor
final class PhoneLock: LockWatching {
    var onLock: () -> Void = {}
    private var awake = UIBackgroundTaskIdentifier.invalid

    init() {
        NotificationCenter.default.addObserver(
            self, selector: #selector(locks), name: UIApplication.protectedDataWillBecomeUnavailableNotification,
            object: nil)
    }

    @objc private func locks() {
        onLock()
        sleep()
    }

    func appLeft() {
        guard awake == .invalid else { return }
        awake = UIApplication.shared.beginBackgroundTask(withName: "lock") { [weak self] in
            // Called on the main thread, and the app sleeps as soon as this returns.
            MainActor.assumeIsolated { self?.locks() }
        }
        if awake == .invalid { onLock() }
    }

    func appIsBack() {
        if !UIApplication.shared.isProtectedDataAvailable { onLock() }
        sleep()
    }

    private func sleep() {
        guard awake != .invalid else { return }
        UIApplication.shared.endBackgroundTask(awake)
        awake = .invalid
    }
}

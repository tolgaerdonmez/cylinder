import ApprovalKeys
import ApproverCore
import ApproverUI
import SwiftUI
import UIKit
import WidgetKit

/// The session, where the owner is in the app, and what the system wants to know about both.
@MainActor
final class AppModel {
    let session: any SessionProviding
    let deck: Deck
    let navigation = PhoneNavigation()
    private let notifications = Notifications()
    private var isInFront = false

    /// One for the process: the views have it, and the app delegate, which iOS makes by itself. Made
    /// before the first view, because iOS also starts the app in the background.
    ///
    /// `nil`: the Info.plist was not filled in, or this build may hold no keys.
    static let shared = make()

    private static func make() -> AppModel? {
        guard let identity = AppIdentity(info: Bundle.main.infoDictionary),
            let ownKeys = try? KeyStores.forThisBuild(identity.keyStore)
        else { return nil }
        var keyStore = ownKeys
        #if DEBUG
        keyStore = DebugOptions.keyStore() ?? ownKeys
        #endif
        return AppModel(identity, keyStore)
    }

    private init(_ identity: AppIdentity, _ keyStore: any KeyStore) {
        session = Sessions.live(
            SessionConfiguration(
                deviceModel: Self.deviceModel, cacheDirectory: identity.cacheDirectory(), keyStore: keyStore,
                notifier: notifications, push: Self.push,
                // One Face ID counts for five minutes. In that time the deck asks for more than a tap.
                lockWatch: PhoneLock()))
        deck = Deck(session: session)
        notifications.opened = { [weak self] in await self?.open($0) }
        // iOS asks for a moment longer, after the app was left. The deck is not seen then.
        notifications.showsDeck = { [weak self] in
            guard let self else { return false }
            return isInFront && navigation.showsDeck
        }
        Task {
            await session.start()
            #if DEBUG
            await DebugOptions.pair(session)
            #endif
        }
        followOutsideFacts()
        getTokens()
    }

    var isPaired: Bool { if case .paired = session.phase { true } else { false } }

    /// A link, also one from a notification. It brings a card to the top and decides nothing.
    func open(_ url: URL) async {
        if let route = await session.open(url) { navigation.follow(route, deck) }
    }

    /// Only once there is something to notify about. iOS asks the owner a single time.
    func askForNotifications() {
        guard isPaired, isInFront else { return }
        Task {
            await notifications.ask()
            await session.notifications.refreshPermission()
        }
    }

    // MARK: Push

    /// `nil` in a build without push.
    private static var push: PushConfiguration? {
        let info = Bundle.main.infoDictionary
        #if targetEnvironment(simulator)
        guard let push = PushConfiguration(info: info, profile: nil) else { return nil }
        return PushConfiguration(topic: push.topic, environment: "sandbox")
        #else
        let profile = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
        return PushConfiguration(info: info, profile: profile.flatMap { try? Data(contentsOf: $0) })
        #endif
    }

    /// The answer comes to `AppDelegate`. No permission is needed for a token, only for showing something.
    private func getTokens() {
        Task { [weak self] in
            for await isNeeded in Observations({ [weak self] in self?.session.push.needsToken ?? false }) where isNeeded {
                UIApplication.shared.registerForRemoteNotifications()
            }
        }
    }

    /// iOS gives half a minute for this.
    func requestEnded() async {
        let work = Task { await refreshInBackground() }
        let limit = Task {
            try? await Task.sleep(for: .seconds(25))
            work.cancel()
        }
        await work.value
        limit.cancel()
    }

    func sceneIs(_ phase: ScenePhase) {
        switch phase {
        case .active:
            session.setForeground(true)
            if !isInFront { deck.appIsBack() }
            isInFront = true
            // Locked at the last look, for example when iOS started the app in the background.
            if case .keysUnavailable = session.phase { Task { await session.start() } }
            askForNotifications()
        case .background:
            isInFront = false
            // Nothing is sent for that. What he answered a moment ago still has to arrive.
            let sending = deck.appLeaves()
            session.setForeground(false)
            if let sending { stayAwake(until: sending) }
            guard isPaired else { return }
            BackgroundTasks.askForRefresh()
            reloadWidget()
        // The Face ID prompt makes the scene inactive: nothing may stop then.
        default: break
        }
    }

    // MARK: Background

    /// iOS gives an app about half a minute after it was left. What did not arrive by then is on the deck
    /// when he comes back.
    private func stayAwake(until work: Task<Void, Never>) {
        var stay = UIBackgroundTaskIdentifier.invalid
        func end() {
            UIApplication.shared.endBackgroundTask(stay)
            stay = .invalid
        }
        stay = UIApplication.shared.beginBackgroundTask(withName: "answers") { end() }
        Task {
            await work.value
            end()
        }
    }

    /// The system ends the app when this goes on after the time is up, so it does not wait for a
    /// silent hub longer than that.
    func refreshInBackground() async {
        BackgroundTasks.askForRefresh()
        let work = Task {
            _ = await session.refreshInBackground()
            reloadWidget()
        }
        await firstOf(work)
    }

    /// Returns when the work is done or this task is cancelled.
    private func firstOf(_ work: Task<Void, Never>) async {
        let (ended, end) = AsyncStream.makeStream(of: Void.self)
        Task {
            await work.value
            end.finish()
        }
        // An iteration of a stream ends when its task is cancelled.
        for await _ in ended {}
        work.cancel()
    }

    // MARK: What shows outside the app

    private struct OutsideFacts: Equatable {
        let isPaired: Bool
        let pending: Int
        let nextExpiry: Date?
        let isLoaded: Bool
    }

    /// `nil` until it is known whether this device is paired.
    private var outsideFacts: OutsideFacts? {
        switch session.phase {
        case .starting, .keysUnavailable: return nil
        case .paired, .unpaired: break
        }
        let isLoaded = if case .loaded = session.pending.state { true } else { false }
        return OutsideFacts(
            isPaired: isPaired, pending: session.menuBar.pending,
            nextExpiry: session.pending.requests.compactMap(\.content?.expiresAt).min(), isLoaded: isLoaded)
    }

    /// Not at every change of the lists: iOS counts the reloads.
    private func followOutsideFacts() {
        Task { [weak self] in
            var last: OutsideFacts?
            for await facts in Observations({ [weak self] in self?.outsideFacts }) {
                guard let self else { return }
                if let facts, facts != last {
                    reloadWidget()
                    // Also when the pairing was already lost at launch.
                    if !facts.isPaired {
                        await notifications.clear()
                        // Apple then tells the hub that the token is gone, also when this phone could not.
                        if Self.push != nil { UIApplication.shared.unregisterForRemoteNotifications() }
                    }
                }
                last = facts ?? last
            }
        }
    }

    private func reloadWidget() { WidgetCenter.shared.reloadTimelines(ofKind: "pending") }

    /// Such as `iPhone17,1`.
    private static var deviceModel: String {
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}

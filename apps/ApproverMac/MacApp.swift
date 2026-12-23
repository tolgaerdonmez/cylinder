import AppKit
import ApprovalKeys
import ApproverCore
import ApproverUI
import Observation

/// What the app holds: one session, one `Inbox`, and the parts only a Mac has.
@MainActor
@Observable
final class MacApp {
    let session: any SessionProviding
    let inbox: Inbox
    let loginItem: LoginItem
    /// `nil` in a debug build, which only prints what it would post.
    let notifications: MacNotifications?

    /// Whether the panel, or the small window in its place, is on screen. Approve works only while one is.
    var isPanelOpen = false { didSet { showsChanged(from: oldValue || isWindowOpen) } }
    var isWindowOpen = false { didSet { showsChanged(from: isPanelOpen || oldValue) } }

    @ObservationIgnored var openWindow: () -> Void = {}
    @ObservationIgnored var closePanel: () -> Void = {}
    @ObservationIgnored var openSettings: () -> Void = {}

    init() {
        let (identity, ownKeys) = Self.keys()
        let keyStore: any KeyStore
        let notifier: any NotificationDelivery
        let admin: (any DeviceAdminProviding)?
        #if DEBUG
        notifications = nil
        keyStore = DebugOptions.keyStore() ?? ownKeys
        notifier = PrintedNotifications()
        admin = DebugOptions.admin()
        loginItem = LoginItem(service: DebugOptions.loginItem())
        #else
        keyStore = ownKeys
        let center = MacNotifications()
        notifications = center
        notifier = center
        admin = DeviceAdmins.live()
        loginItem = LoginItem()
        #endif
        session = Sessions.live(
            SessionConfiguration(
                deviceModel: Self.model, cacheDirectory: identity.cacheDirectory(), keyStore: keyStore,
                notifier: notifier))
        inbox = Inbox(session: session, admin: admin)
        TextSize.shared.scale = Self.textSizes.first { $0 == UserDefaults.standard.double(forKey: Self.textSizeKey) } ?? 1
        askForNotificationsOncePaired()
    }

    private func showsChanged(from wasShown: Bool) {
        let isShown = isPanelOpen || isWindowOpen
        if isShown != wasShown { if isShown { inbox.opens() } else { inbox.closes() } }
    }

    // MARK: Text size

    private static let textSizeKey = "textSize"
    private static let textSizes = TextSize.choices.map(\.scale)

    var textSize: CGFloat {
        get { TextSize.shared.scale }
        set {
            TextSize.shared.scale = newValue
            UserDefaults.standard.set(Double(newValue), forKey: Self.textSizeKey)
        }
    }

    // MARK: What is going on

    /// A prompt is up, an answer is on its way, a phone is being added, or the owner is comparing the six words.
    /// The panel then stays open: a click on the Touch ID prompt or on a window of `cy` is a click outside of it.
    var isAnswering: Bool {
        switch session.pairing.phase {
        case .claiming, .keyCheck: true
        default: inbox.isAnswering
        }
    }

    /// The owner is at the Mac then, and knows what the question is about.
    private func askForNotificationsOncePaired() {
        guard let notifications else { return }
        withObservationTracking {
            if case .paired = session.phase { Task { await notifications.ask() } }
        } onChange: { [weak self] in
            Task { @MainActor in self?.askForNotificationsOncePaired() }
        }
    }

    /// An app that cannot keep keys can do nothing, so it says so and ends.
    private static func keys() -> (AppIdentity, any KeyStore) {
        if let identity = AppIdentity(info: Bundle.main.infoDictionary),
            let store = try? KeyStores.forThisBuild(identity.keyStore)
        {
            return (identity, store)
        }
        let alert = NSAlert()
        alert.messageText = "This build of Cylinder Approver cannot keep keys"
        alert.informativeText =
            "It is not signed and hardened as it has to be. Build it with apps/scripts/mac-build.sh. Nothing was changed."
        alert.addButton(withTitle: "Quit")
        NSApplication.shared.activate()
        alert.runModal()
        exit(1)
    }

    /// For example `Mac16,1`.
    private static var model: String {
        var size = 0
        guard sysctlbyname("hw.model", nil, &size, nil, 0) == 0, size > 0 else { return "Mac" }
        var name = [UInt8](repeating: 0, count: size)
        guard sysctlbyname("hw.model", &name, &size, nil, 0) == 0 else { return "Mac" }
        return String(decoding: name.prefix { $0 != 0 }, as: UTF8.self)
    }
}

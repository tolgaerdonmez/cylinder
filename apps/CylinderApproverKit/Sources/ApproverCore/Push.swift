// Push: the token goes to the hub, and a push gets its text from the request it is about.
import ApprovalProtocol
import Foundation
import HubClient
import Observation
import Synchronization
import UserNotifications

@MainActor
@Observable
final class PushRegistrar: PushProviding {
    private(set) var reach: PushReach
    private(set) var needsToken = false
    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private var token: Data?
    @ObservationIgnored private var isOffered = false

    init(_ link: HubLink) {
        self.link = link
        reach = Self.start(link.configuration)
    }

    private static func start(_ configuration: SessionConfiguration) -> PushReach {
        configuration.platform == .macos ? .notNeeded : configuration.push == nil ? .off(.build) : .unknown
    }

    /// At every connection: the hub may have a key now, or have lost its folder with the token in it.
    /// It is asked only when this build could use push at all.
    func check() async {
        guard link.configuration.push != nil, link.pairing != nil,
            let info = try? await link.call({ try await $0.info() })
        else { return }
        isOffered = info.features.push
        needsToken = isOffered && token == nil
        if isOffered { await register() } else { reach = .off(.hub) }
    }

    func setToken(_ token: Data) async {
        needsToken = false
        guard token != self.token || reach != .on else { return }
        self.token = token
        await register()
    }

    func tokenFailed() {
        needsToken = false
        token = nil
        if isOffered { reach = .off(.system) }
    }

    /// Without an answer nothing is known, and the next connection tries again.
    private func register() async {
        guard isOffered, let push = link.configuration.push, let token else { return }
        let target = PushTarget(token: Hex.encode(token), topic: push.topic, environment: push.environment)
        do {
            try await link.call { try await $0.setPushTarget(target) }
            reach = .on
        } catch {
            if error.refusal?.code == .pushUnavailable { reach = .off(.hub) }
        }
    }

    func clear() {
        isOffered = false
        needsToken = false
        token = nil
        reach = Self.start(link.configuration)
    }
}

// MARK: - What this build may register

extension PushConfiguration {
    /// `nil` in a build without push (`APPROVER_PUSH` in the signing file).
    ///
    /// `profile` is the app's `embedded.mobileprovision`. Which of Apple's two services knows this app
    /// stands only there: a build for distribution is signed a second time after it was built, so no
    /// build setting knows it. An app from the App Store has no profile.
    public init?(info: [String: Any]?, profile: Data?) {
        guard info?["ApproverPush"] as? String == "YES", let topic = info?["CFBundleIdentifier"] as? String,
            !topic.isEmpty
        else { return nil }
        guard let profile else {
            self.init(topic: topic, environment: "production")
            return
        }
        switch Self.entitlements(of: profile)?["aps-environment"] as? String {
        case "development": self.init(topic: topic, environment: "sandbox")
        case "production": self.init(topic: topic, environment: "production")
        default: return nil
        }
    }

    /// A profile is a property list inside a signature. The system checked that one before it started the app.
    private static func entitlements(of profile: Data) -> [String: Any]? {
        guard let start = profile.range(of: Data("<?xml".utf8)),
            let end = profile.range(of: Data("</plist>".utf8), in: start.lowerBound..<profile.endIndex)
        else { return nil }
        let list = try? PropertyListSerialization.propertyList(
            from: profile[start.lowerBound..<end.upperBound], format: nil)
        return (list as? [String: Any])?["Entitlements"] as? [String: Any]
    }
}

// MARK: - The text of a push

enum PushTextImplementation {
    @MainActor
    static func rewrite(_ message: PushMessage, _ configuration: SessionConfiguration) async -> PushArrival? {
        let id = message.requestID
        guard message.state == nil, let link = await HubLink.opened(configuration) else { return nil }
        async let summary = try? link.call { try await $0.summary(since: nil, waitSeconds: nil) }
        guard let row = try? await link.call({ try await $0.request(id) }), row.id == id,
            let checked = Verifier.check(row, link)
        else { return nil }
        let badge = await summary.map(link.decidable)
        let cache = SnapshotCache(directory: configuration.cacheDirectory)
        var memory = cache.notifications()
        let request = RequestModel(checked, row: row, link: link)
        guard let text = NotificationPolicy.about(request, details: memory.showsDetails) else { return nil }
        // The app does not post it a second time, and takes it away when the request is over.
        let isNew = memory.posted.insert(id).inserted
        cache.save(memory)
        switch row.state {
        case .pending, .submitted:
            let isQuiet = !isNew || row.state != .pending
            return PushArrival(
                title: text.title, body: text.body, badge: badge, isQuiet: isQuiet,
                isTimeSensitive: !isQuiet && request.content?.tier == .strong)
        // Apple kept the push while the phone was away, and meanwhile somebody answered.
        default:
            return PushArrival(
                title: "A request is over", body: "On \(request.box)", badge: badge,
                isQuiet: true, isTimeSensitive: false)
        }
    }
}

/// Answers one push, for the notification service extension: with the checked text, or unchanged when
/// there is none or the time is up. Only the first answer counts.
///
/// Unchecked, because the content and the handler are not `Sendable`: `isGiven` lets one caller
/// through, and nothing else touches them.
public final class PushAnswer: @unchecked Sendable {
    private let content: UNNotificationContent
    private let handler: (UNNotificationContent) -> Void
    private let isGiven = Mutex(false)

    public init(_ content: UNNotificationContent, _ handler: @escaping (UNNotificationContent) -> Void) {
        self.content = content
        self.handler = handler
    }

    /// `configuration` is `nil` in a build without its settings.
    public func work(_ configuration: SessionConfiguration?) async {
        guard let configuration, let message = PushMessage(content.userInfo) else { return give(nil) }
        give(await PushText.rewrite(message, configuration))
    }

    public func timeIsUp() { give(nil) }

    private func give(_ arrival: PushArrival?) {
        let isFirst = isGiven.withLock { isGiven in
            defer { isGiven = true }
            return !isGiven
        }
        guard isFirst else { return }
        guard let arrival, let changed = content.mutableCopy() as? UNMutableNotificationContent else {
            return handler(content)
        }
        changed.title = arrival.title
        changed.body = arrival.body
        if let badge = arrival.badge { changed.badge = NSNumber(value: badge) }
        if arrival.isQuiet {
            changed.sound = nil
            changed.interruptionLevel = .passive
        } else if arrival.isTimeSensitive {
            changed.interruptionLevel = .timeSensitive
        }
        handler(changed)
    }
}

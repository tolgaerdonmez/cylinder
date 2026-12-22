import ApprovalProtocol
import Foundation
import HubClient
import Observation

/// Which notifications there are, and when. One for each new request this device may decide, one for
/// each change of the approver devices, nothing else, each once.
enum NotificationPolicy {
    /// All requests that failed a check share one notification: whoever answers on the hub's address
    /// can make any number of them, with any text.
    static let unverifiedID = "unverified-requests"

    /// What to post and to remove for the lists as they are now. Call it only after the hub answered.
    static func changes(
        requests: [RequestModel], notices: [DeviceNotice], badge: Int, memory: inout NotificationMemory
    ) -> NotificationChanges {
        let mine = requests.filter(\.canDeny)
        var current = mine.filter { $0.failure == nil }.compactMap { about($0, details: memory.showsDetails) }
        if mine.contains(where: { $0.failure != nil }) { current.append(unverified) }
        current += notices.map(about)
        let ids = Set(current.map(\.id))
        let post = current.filter { !memory.posted.contains($0.id) }
        let remove = memory.posted.subtracting(ids).sorted()
        memory.posted = ids
        return NotificationChanges(post: post, remove: remove, badge: badge)
    }

    /// `nil` for a request whose signed body cannot be read.
    static func about(_ request: RequestModel, details: Bool) -> OwnerNotification? {
        guard let content = request.content, request.failure == nil else { return nil }
        let title = content.tier == .strong ? "A strong request is waiting" : "A request is waiting"
        return OwnerNotification(
            id: request.id, title: title, body: details ? "\(request.box): \(content.title)" : "On \(request.box)",
            link: URL(string: "cylinder-approver://request/\(request.id)"))
    }

    private static let unverified = OwnerNotification(
        id: unverifiedID, title: "A request could not be verified",
        body: "It was not signed by one of your boxes. It can only be denied.",
        link: URL(string: "cylinder-approver://pending"))

    private static func about(_ notice: DeviceNotice) -> OwnerNotification {
        OwnerNotification(
            id: "device-\(notice.id)",
            title: notice.change == .added ? "New approver device" : "Approver device removed",
            body: notice.change == .added
                ? "\(notice.deviceName) can now approve requests. If you did not add it, remove it on your Mac."
                : "\(notice.deviceName) can no longer approve requests.",
            link: nil)
    }
}

@MainActor
@Observable
final class NotificationCenterModel: NotificationsProviding {
    private var memory: NotificationMemory
    @ObservationIgnored private let cache: SnapshotCache
    @ObservationIgnored private let configuration: SessionConfiguration
    @ObservationIgnored private let push: PushRegistrar
    /// Deliveries in the order they were decided.
    @ObservationIgnored private var delivery: Task<Void, Never>?

    init(_ configuration: SessionConfiguration, cache: SnapshotCache, push: PushRegistrar) {
        self.configuration = configuration
        self.cache = cache
        self.push = push
        memory = cache.notifications()
    }

    var showsDetails: Bool {
        get { memory.showsDetails }
        set {
            memory = cache.notifications()
            memory.showsDetails = newValue
            cache.save(memory)
        }
    }

    /// The Mac app is always connected; the phone only while it is open.
    var canArriveLate: Bool { configuration.platform != .macos && !push.isRegistered }

    func update(requests: [RequestModel], notices: [DeviceNotice], badge: Int) {
        // The extension may have written since.
        var memory = cache.notifications()
        let before = memory
        let changes = NotificationPolicy.changes(requests: requests, notices: notices, badge: badge, memory: &memory)
        if memory != before { cache.save(memory) }
        self.memory = memory
        deliver(changes)
    }

    /// Unpaired: nothing waits here any more.
    func clear() {
        let posted = cache.notifications().posted
        cache.wipe()
        memory = cache.notifications()
        deliver(NotificationChanges(post: [], remove: posted.sorted(), badge: 0))
    }

    private func deliver(_ changes: NotificationChanges) {
        guard let notifier = configuration.notifier else { return }
        let before = delivery
        delivery = Task {
            await before?.value
            await notifier.deliver(changes)
        }
    }

    /// For the background, where the process may be stopped right after.
    func delivered() async { await delivery?.value }
}

// MARK: - Push

@MainActor
@Observable
final class PushRegistrar: PushProviding {
    private(set) var isOffered = false
    private(set) var isRegistered = false
    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private var token: Data?
    @ObservationIgnored private var registered: Data?

    init(_ link: HubLink) { self.link = link }

    /// Asks the hub only when this build could use push at all.
    func check() async {
        guard link.configuration.push != nil, link.pairing != nil,
            let info = try? await link.call({ try await $0.info() })
        else { return }
        isOffered = info.features.push
        if !isOffered {
            isRegistered = false
            registered = nil
        }
        await register()
    }

    func setToken(_ token: Data) async {
        self.token = token
        await register()
    }

    private func register() async {
        guard isOffered, let push = link.configuration.push, let token, token != registered else { return }
        let target = PushTarget(token: Hex.encode(token), topic: push.topic, environment: push.environment)
        do {
            try await link.call { try await $0.setPushTarget(target) }
            registered = token
            isRegistered = true
        } catch {
            if error.refusal?.code == .pushUnavailable { isOffered = false }
        }
    }

    func clear() {
        isOffered = false
        isRegistered = false
        registered = nil
    }
}

enum PushTextImplementation {
    @MainActor
    static func rewrite(_ message: PushMessage, _ configuration: SessionConfiguration) async -> OwnerNotification? {
        let id = message.requestID
        guard message.state == nil, let link = await HubLink.opened(configuration),
            let row = try? await link.call({ try await $0.request(id) }), row.id == id, row.state == .pending,
            let checked = Verifier.check(row, link)
        else { return nil }
        let cache = SnapshotCache(directory: configuration.cacheDirectory)
        var memory = cache.notifications()
        guard
            let notification = NotificationPolicy.about(
                RequestModel(checked, row: row, link: link), details: memory.showsDetails)
        else { return nil }
        // The app does not post it a second time.
        memory.posted.insert(id)
        cache.save(memory)
        return notification
    }
}

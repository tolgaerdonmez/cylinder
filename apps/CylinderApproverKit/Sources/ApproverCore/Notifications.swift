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

    /// What to post and to remove for the lists as they are now. Call it only after the hub answered. `known`:
    /// requests that are no news to him, though they were not in the list a moment ago.
    static func changes(
        requests: [RequestModel], notices: [DeviceNotice], badge: Int, known: Set<String> = [],
        memory: inout NotificationMemory
    ) -> NotificationChanges {
        let mine = requests.filter(\.canDeny)
        var current = mine.filter { $0.failure == nil }.compactMap { about($0, details: memory.showsDetails) }
        if mine.contains(where: { $0.failure != nil }) { current.append(unverified) }
        current += notices.map(about)
        let ids = Set(current.map(\.id))
        let post = current.filter { !memory.posted.contains($0.id) && !known.contains($0.id) }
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
    private(set) var isAllowed: Bool?
    private var memory: NotificationMemory
    @ObservationIgnored private let cache: SnapshotCache
    @ObservationIgnored private let configuration: SessionConfiguration
    /// Deliveries in the order they were decided.
    @ObservationIgnored private var delivery: Task<Void, Never>?
    /// Taken back here, and when.
    @ObservationIgnored private var takenBack: [String: ContinuousClock.Instant] = [:]

    init(_ configuration: SessionConfiguration, cache: SnapshotCache) {
        self.configuration = configuration
        self.cache = cache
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

    func refreshPermission() async { isAllowed = await configuration.notifier?.isAllowed() }

    /// He takes an answer back here. That its request waits again is no news to him, unless its box says so only
    /// much later.
    func takesBack(_ id: String) { takenBack[id] = .now }

    func update(requests: [RequestModel], notices: [DeviceNotice], badge: Int) {
        // The extension may have written since.
        var memory = cache.notifications()
        let before = memory
        takenBack = takenBack.filter { .now - $0.value < .seconds(15) }
        let changes = NotificationPolicy.changes(
            requests: requests, notices: notices, badge: badge, known: Set(takenBack.keys), memory: &memory)
        if memory != before { cache.save(memory) }
        self.memory = memory
        deliver(changes)
    }

    /// Unpaired: nothing waits here any more.
    func clear() {
        takenBack.removeAll()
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

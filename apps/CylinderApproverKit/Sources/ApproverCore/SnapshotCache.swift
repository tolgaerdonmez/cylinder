// What is on disk: the last lists, for an app that starts without its hub, and two small files for
// the widget and the notifications. Display only. Keys, the owner's key, the roster and hub addresses
// are in the Keychain item and never here, and a request read from here is checked like any other.
import ApprovalProtocol
import Foundation
import HubClient

struct Snapshot: Codable {
    static let version = 1

    struct Notice: Codable {
        let id: String
        let isAdded: Bool
        let name: String
        let platform: DevicePlatform
        let at: UnixMs
    }

    var v = Self.version
    /// The pairing it belongs to.
    let device: String
    var requests: [HubRequest] = []
    var requestsAsOf: UnixMs?
    var summary: HubSummary?
    var lastAskedAt: UnixMs?
    var grants: [HubGrant] = []
    var grantCounts = TierCounts()
    var grantsAsOf: UnixMs?
    var activity: [ActivityItem] = []
    var days: [DayStats] = []
    var activityAsOf: UnixMs?
    var boxes: [BoxStatus] = []
    var devices: [DeviceStatus] = []
    var rosterAsOf: UnixMs?
    var notices: [Notice] = []

    init(device: String) { self.device = device }
}

/// Which notifications were posted, and how much they may say. In a file and not in the preferences,
/// because the notification extension needs it too.
struct NotificationMemory: Codable, Hashable {
    var v = 1
    var showsDetails = false
    /// Identifiers of posted notifications that still count.
    var posted: Set<String> = []
}

struct SnapshotCache: Sendable {
    let directory: URL

    private var snapshotFile: URL { directory.appending(path: "snapshot-v1.json") }
    private var widgetFile: URL { directory.appending(path: "widget-v1.json") }
    private var notificationFile: URL { directory.appending(path: "notifications-v1.json") }

    /// Anything that is not a snapshot of this pairing in this version is deleted.
    func load(for device: String) -> Snapshot? {
        let snapshot: Snapshot? = read(snapshotFile)
        guard let snapshot, snapshot.v == Snapshot.version, snapshot.device == device else {
            delete(snapshotFile)
            return nil
        }
        return snapshot
    }

    func save(_ snapshot: Snapshot) { write(snapshot, to: snapshotFile) }

    func widget() -> WidgetSnapshot? { read(widgetFile) }
    func save(_ widget: WidgetSnapshot) { write(widget, to: widgetFile) }

    func notifications() -> NotificationMemory { read(notificationFile) ?? NotificationMemory() }
    func save(_ memory: NotificationMemory) { write(memory, to: notificationFile) }

    /// The pairing is gone. The owner's choice about details stays.
    func wipe() {
        delete(snapshotFile)
        delete(widgetFile)
        var memory = notifications()
        memory.posted = []
        save(memory)
    }

    // MARK: Files

    private func read<T: Decodable>(_ file: URL) -> T? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        return try? ContractJSON.decoder().decode(T.self, from: data)
    }

    /// Only this user reads it. A cache that cannot be written is no reason to stop.
    private func write(_ value: some Encodable, to file: URL) {
        let files = FileManager.default
        do {
            try files.createDirectory(
                at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try ContractJSON.encoder().encode(value)
                .write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            try files.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path(percentEncoded: false))
        } catch {
            delete(file)
        }
    }

    private func delete(_ file: URL) { try? FileManager.default.removeItem(at: file) }
}

enum WidgetSnapshotImplementation {
    /// The widget runs in its own process. It has the auth key through the shared access group.
    @MainActor
    static func fetch(_ configuration: SessionConfiguration) async -> WidgetSnapshot? {
        let cache = SnapshotCache(directory: configuration.cacheDirectory)
        guard let link = await HubLink.opened(configuration),
            let summary = try? await link.call({ try await $0.summary(since: nil, waitSeconds: nil) })
        else { return cache.widget() }
        let snapshot = WidgetSnapshot(summary, at: link.now)
        cache.save(snapshot)
        return snapshot
    }
}

extension WidgetSnapshot {
    init(_ summary: HubSummary, at time: Date) {
        self.init(pending: summary.pending, nextExpiryAt: summary.nextExpiryAt?.date, asOf: time)
    }
}

extension HubLink {
    /// A link for a process that makes one call: the widget or the notification extension.
    static func opened(_ configuration: SessionConfiguration) async -> HubLink? {
        guard let pairing = try? await configuration.keyStore.load() else { return nil }
        let link = HubLink(configuration, pace: Pace())
        return link.adopt(pairing) ? link : nil
    }
}

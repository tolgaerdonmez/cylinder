import ApprovalProtocol
import Foundation
import HubClient
import Observation

/// Boxes and approver devices. Which ones exist, their keys, tiers and whether a box is enforced come
/// from the roster the owner signed; the hub only adds when it last saw them and its counts.
@MainActor
@Observable
final class RosterStore: RosterProviding {
    private(set) var boxes: [BoxModel] = []
    private(set) var devices: [DeviceModel] = []
    private(set) var notices: [DeviceNotice] = []
    private var progress = ListProgress()

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private(set) var boxStatus: [BoxStatus] = []
    @ObservationIgnored private(set) var deviceStatus: [DeviceStatus] = []
    @ObservationIgnored private lazy var refresher = Refresher { [weak self] in await self?.load() }
    /// The owner signed a newer roster.
    @ObservationIgnored var onNewRoster: (_ old: VerifiedRoster) async -> Void = { _ in }
    @ObservationIgnored var onLoaded: () -> Void = {}
    @ObservationIgnored var onDismissed: () -> Void = {}

    init(_ link: HubLink) { self.link = link }

    var state: ListState { progress.state(link) }
    var asOf: Date? { progress.asOf }

    func refresh() async { await refresher.run() }
    func refreshSoon() { refresher.runSoon(after: link.pace.gather) }
    func refreshReportsSoon() { refresher.runSoon(after: link.pace.gatherReports) }

    private func load() async {
        do {
            let answer = try await link.call { try await $0.roster() }
            // Anything but a newer roster of the owner changes nothing.
            if let old = await link.accept(answer.roster) {
                note(from: old)
                await onNewRoster(old)
            }
            let list = try await link.call { try await $0.devices() }
            boxStatus = answer.boxes
            deviceStatus = list.devices
            rebuild()
            progress.loaded(at: link.now)
            onLoaded()
        } catch {
            progress.failed(error)
        }
    }

    func restore(boxes: [BoxStatus], devices: [DeviceStatus], notices: [DeviceNotice], asOf: Date?) {
        boxStatus = boxes
        deviceStatus = devices
        self.notices = notices
        progress.asOf = asOf
        rebuild()
    }

    func clear() {
        boxStatus = []
        deviceStatus = []
        notices = []
        progress = ListProgress()
        rebuild()
    }

    func rebuild() {
        let roster = link.roster?.roster
        let boxes = (roster?.boxes ?? []).map { box in
            let status = boxStatus.first { $0.name == box.name }
            return BoxModel(
                id: box.name, kind: box.kind, isEnforced: box.enforced, keyFingerprint: box.key.fingerprint ?? "",
                lastSeenAt: status?.lastSeenAt?.date, isFresh: status?.fresh ?? false, pending: status?.pending ?? 0,
                activeGrants: status?.activeGrants ?? 0)
        }
        let devices = (roster?.devices ?? []).map { device in
            let status = deviceStatus.first { $0.id == device.id }
            return DeviceModel(
                id: device.id, name: device.name, platform: device.platform, isThisDevice: device.id == link.deviceID,
                keyFingerprint: device.authKey.fingerprint ?? "", presence: device.presence, tiers: device.tiers,
                addedAt: device.addedAt.date, lastSeenAt: status?.lastSeenAt?.date,
                lastDecisionAt: status?.lastDecisionAt?.date)
        }
        if boxes != self.boxes { self.boxes = boxes }
        if devices != self.devices { self.devices = devices }
    }

    func lastSeen(_ box: String) -> Date? { boxes.first { $0.id == box }?.lastSeenAt }

    // MARK: Who may approve has changed

    private func note(from old: VerifiedRoster) {
        guard let new = link.roster?.roster else { return }
        func notices(_ change: DeviceNotice.Change, _ devices: [RosterDevice], not others: [RosterDevice])
            -> [DeviceNotice]
        {
            devices.filter { device in
                // Another decide key under a known id is another approver.
                device.id != link.deviceID
                    && !others.contains { $0.id == device.id && $0.decideKey == device.decideKey }
            }.map {
                DeviceNotice(
                    id: "\($0.id)@\(new.version)", change: change, deviceName: $0.name, platform: $0.platform,
                    at: new.issuedAt.date)
            }
        }
        self.notices +=
            notices(.added, new.devices, not: old.roster.devices)
            + notices(.removed, old.roster.devices, not: new.devices)
    }

    func dismiss(_ notice: DeviceNotice) {
        notices.removeAll { $0.id == notice.id }
        onDismissed()
    }
}

import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The machines with agents, and the devices that may approve. The owner signed both lists.
public struct BoxesView: View {
    private let session: any SessionProviding
    private let navigation: ApproverNavigation
    private let admin: (any DeviceAdminProviding)?

    /// `admin`: on the Mac, `DeviceAdmins.live()`. Without it devices are only shown.
    public init(session: any SessionProviding, navigation: ApproverNavigation, admin: (any DeviceAdminProviding)? = nil) {
        self.session = session
        self.navigation = navigation
        self.admin = admin
    }

    @State private var isAddingDevice = false

    public var body: some View {
        let roster = session.roster
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ConnectionBanner(session: session, asOf: roster.state.asOf)
                AttentionBanners(session: session)
                SectionHead("Boxes").padding(.top, 12).padding(.bottom, 4)
                ForEach(roster.boxes) { box in
                    Button { navigation.push(.box(name: box.id), in: .boxes) } label: { BoxRow(box: box) }
                        .buttonStyle(.row)
                    Divider().padding(.leading, Metrics.pad + 40)
                }
                SectionHead("Approver devices").padding(.top, 20).padding(.bottom, 4)
                ForEach(roster.devices) { device in
                    Button { navigation.push(.device(id: device.id), in: .boxes) } label: { DeviceRow(device: device) }
                        .buttonStyle(.row)
                    Divider().padding(.leading, Metrics.pad + 40)
                }
                if admin != nil {
                    Button("Add an approver device…", systemImage: "plus") { isAddingDevice = true }
                        .padding(Metrics.pad)
                } else {
                    Text("Approver devices are added and removed on your Mac.")
                        .font(.footnote).foregroundStyle(.secondary).padding(Metrics.pad)
                }
            }
            .dimmed(roster.state.isStale)
        }
        .refreshable { await roster.refresh() }
        // The counts of the boxes and the last answers are reports that come without an event of their
        // own: asked for when the page appears and when something was decided.
        .task(id: session.menuBar.pending) { await roster.refresh() }
        .plainContent()
        .navigationTitle(ApproverNavigation.Place.boxes.title)
        .sheet(isPresented: $isAddingDevice) {
            if let admin { AddDeviceView(admin: admin) }
        }
    }
}

struct BoxRow: View {
    let box: BoxModel

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            RowSymbol(name: box.kind == "macos" ? "laptopcomputer" : "server.rack").accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                FlexRow {
                    Text(verbatim: box.id).font(.body.weight(.medium))
                    if !box.isEnforced { Chip("advisory", .caution) }
                    Spacer(minLength: 4)
                    Live { now in
                        HStack(spacing: 5) {
                            Circle().fill(box.isFresh ? AnyShapeStyle(Tone.good) : AnyShapeStyle(Tone.caution))
                                .frame(width: 8, height: 8).accessibilityHidden(true)
                            Text(verbatim: seen(now)).font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                    .keepsItsWidth()
                }
                Text(verbatim: "\(Wording.boxKind(box.kind)) · \(box.pending) waiting · \(Wording.count(box.activeGrants, "active grant"))")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
            Chevron().padding(.top, 4)
        }
        .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
        .accessibilityElement(children: .combine)
    }

    private func seen(_ now: Date) -> String {
        if box.isFresh { return "connected" }
        return box.lastSeenAt.map { "seen \(Wording.ago($0, now: now))" } ?? "never seen"
    }
}

struct BoxView: View {
    let session: any SessionProviding
    let name: String

    var body: some View {
        ScrollView {
            if let box = session.roster.boxes.first(where: { $0.id == name }) {
                VStack(alignment: .leading, spacing: 0) {
                    if !box.isEnforced {
                        Banner(
                            Message(
                                look: .caution, symbol: "exclamationmark.shield", title: "Advisory only",
                                lines: [
                                    "Agents on \(box.id) run as the same user as cylinder. They could act without an approval, so an approval there is a record and not a guard."
                                ]))
                    }
                    Live { now in
                        VStack(spacing: 0) {
                            FactRow("Kind", Wording.boxKind(box.kind))
                            FactRow("Approvals", box.isEnforced ? "Enforced" : "Advisory")
                            FactRow("Last seen", box.lastSeenAt.map { Wording.ago($0, now: now) } ?? "Never")
                            FactRow("Requests waiting", "\(box.pending)")
                            FactRow("Active grants", "\(box.activeGrants)")
                            FactRow("Key", Fingerprint.grouped(box.keyFingerprint), monospaced: true)
                        }
                        .padding(.vertical, 8)
                    }
                }
            } else {
                Text("This box is not on your list any more.").foregroundStyle(.secondary).padding(Metrics.pad)
            }
        }
        .plainContent()
        .navigationTitle(name)
        .inlineTitle()
    }
}

struct DeviceRow: View {
    let device: DeviceModel

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            RowSymbol(name: device.platform == .ios ? "iphone" : "laptopcomputer").accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                FlexRow {
                    Text(verbatim: device.name).font(.body.weight(.medium))
                    if device.isThisDevice { Chip("this device") }
                }
                Live { now in
                    Text(
                        verbatim: device.lastDecisionAt.map { "Last answer \(Wording.ago($0, now: now))" }
                            ?? "No answer yet"
                    )
                    .font(.footnote).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Chevron().padding(.top, 4)
        }
        .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
        .accessibilityElement(children: .combine)
    }
}

struct DeviceView: View {
    let session: any SessionProviding
    let admin: (any DeviceAdminProviding)?
    let id: String
    @State private var asks = false

    var body: some View {
        ScrollView {
            if let device = session.roster.devices.first(where: { $0.id == id }) {
                VStack(alignment: .leading, spacing: 0) {
                    Live { now in
                        VStack(spacing: 0) {
                            FactRow("Kind", Wording.platform(device.platform))
                            FactRow("Approves with", Wording.presence(device.presence, on: device.platform))
                            FactRow("May decide", Wording.tiers(device.tiers))
                            FactRow("Added", Wording.moment(device.addedAt, now: now))
                            FactRow("Last seen", device.lastSeenAt.map { Wording.ago($0, now: now) } ?? "Never")
                            FactRow("Last answer", device.lastDecisionAt.map { Wording.ago($0, now: now) } ?? "None yet")
                            FactRow("Key", Fingerprint.grouped(device.keyFingerprint), monospaced: true)
                        }
                        .padding(.vertical, 8)
                    }
                    if device.isThisDevice {
                        UnpairButton(session: session).padding(Metrics.pad)
                    } else if let admin {
                        remove(device, admin)
                    } else {
                        Text(verbatim: "To remove this device, open Boxes in the Mac app, or run on your Mac:")
                            .font(.footnote).foregroundStyle(.secondary).padding([.horizontal, .top], Metrics.pad)
                        CommandText("cy device remove \(Wording.shellWord(device.name))").padding(Metrics.pad)
                    }
                }
            } else {
                Text("This device is not on your list any more.").foregroundStyle(.secondary).padding(Metrics.pad)
            }
        }
        .plainContent()
        .navigationTitle(session.roster.devices.first { $0.id == id }?.name ?? "Device")
        .inlineTitle()
    }

    @ViewBuilder private func remove(_ device: DeviceModel, _ admin: any DeviceAdminProviding) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Button("Remove this device…", role: .destructive) { asks = true }
                .disabled(admin.phase == .removing(name: device.name))
                .confirmationDialog("Remove “\(device.name)”?", isPresented: $asks, titleVisibility: .visible) {
                    Button("Remove it", role: .destructive) { Task { await admin.removeDevice(named: device.name) } }
                } message: {
                    Text("It can no longer approve or deny. cylinder asks for your owner key next.")
                }
            if let message = AddDeviceView.removal(admin.phase, name: device.name) { Banner(message) }
        }
        .padding(Metrics.pad)
    }
}

/// Takes this device out of the pairing, after a question.
struct UnpairButton: View {
    let session: any SessionProviding
    @State private var asks = false

    var body: some View {
        Button("Unpair this device…", role: .destructive) { asks = true }
            .confirmationDialog("Unpair this device?", isPresented: $asks, titleVisibility: .visible) {
                Button("Unpair", role: .destructive) { Task { await session.unpair() } }
            } message: {
                Text("Its keys are deleted, and it can no longer approve or deny. You can pair it again.")
            }
    }
}

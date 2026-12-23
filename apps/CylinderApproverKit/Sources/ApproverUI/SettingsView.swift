import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The settings of both apps. An app puts its own rows, such as "Start at login", into `extra`.
public struct SettingsView<Extra: View>: View {
    private let session: any SessionProviding
    private let extra: Extra
    @Environment(\.scenePhase) private var scenePhase

    public init(session: any SessionProviding, @ViewBuilder extra: () -> Extra) {
        self.session = session
        self.extra = extra()
    }

    public var body: some View {
        Form {
            extra
            Section {
                #if os(iOS)
                if session.notifications.isAllowed == false { NotificationsAreOff() }
                #endif
                Toggle("Show details in notifications", isOn: showsDetails)
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Off: a notification names the box and whether the request is strong. On: also what cylinder calls it. Never the agent's words.")
                    if session.notifications.isAllowed != false, let reach = Wording.reach(session.push.reach) {
                        Text(reach)
                    }
                }
            }
            if case .paired(let device) = session.phase {
                Section("This device") {
                    LabeledContent("Name", value: device.name)
                    LabeledContent("May decide", value: Wording.tiers(device.tiers))
                    LabeledContent("Approves with", value: Wording.presence(device.presence, on: .current))
                    fingerprint("Its key", device.keyFingerprint)
                    UnpairButton(session: session)
                }
                Section {
                    LabeledContent("Address") {
                        Text(verbatim: device.hubAddress).font(.callout.monospaced()).unhyphenated().textSelection(.enabled)
                    }
                    fingerprint("Owner key", device.ownerKeyFingerprint)
                } header: {
                    Text("Hub")
                } footer: {
                    Text("Both come from the pairing. Only a list you signed can change the address.")
                }
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Settings")
        .inlineTitle()
        // Also when he is back from the system's settings.
        .task(id: scenePhase) { await session.notifications.refreshPermission() }
    }

    private func fingerprint(_ name: String, _ value: String) -> some View {
        LabeledContent(name) {
            Text(verbatim: Fingerprint.grouped(value)).font(.callout.monospaced()).unhyphenated().textSelection(.enabled)
        }
    }

    private var showsDetails: Binding<Bool> {
        Binding { session.notifications.showsDetails } set: { session.notifications.showsDetails = $0 }
    }
}

extension SettingsView where Extra == EmptyView {
    public init(session: any SessionProviding) { self.init(session: session) { EmptyView() } }
}

#if os(iOS)
/// The Mac app has a row of its own for it.
private struct NotificationsAreOff: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        Text("Notifications are turned off, so nothing tells you about a request.")
        Button {
            if let url = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(url) }
        } label: {
            HStack {
                Text("Turn them on…").fontWeight(.semibold)
                Spacer()
                Image(systemName: "arrow.up.forward").accessibilityHidden(true)
            }
        }
    }
}
#endif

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

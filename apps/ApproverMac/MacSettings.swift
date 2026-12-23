import AppKit
import ApproverUI
import ServiceManagement
import SwiftUI

/// The settings of both apps, with the rows only a Mac has on top.
struct MacSettings: View {
    let app: MacApp

    var body: some View {
        SettingsView(session: app.session) {
            Section {
                Toggle("Start at login", isOn: Binding { app.loginItem.isOn } set: { app.loginItem.set($0) })
                if app.loginItem.needsPermission {
                    row("macOS waits for your permission.") { SMAppService.openSystemSettingsLoginItems() }
                }
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    Text("The app hears about requests only while it runs.")
                    if let problem = app.loginItem.problem {
                        Text(verbatim: "That did not work: \(problem)").foregroundStyle(.primary)
                    }
                }
            }
            Section {
                Picker("Text size", selection: Binding { app.textSize } set: { app.textSize = $0 }) {
                    ForEach(TextSize.choices, id: \.scale) { Text($0.name).tag($0.scale) }
                }
            }
            if let notifications = app.notifications { permission(notifications) }
        }
        .frame(width: 520, height: 700)
        .task { await refresh() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            Task { await refresh() }
        }
    }

    @ViewBuilder private func permission(_ notifications: MacNotifications) -> some View {
        switch notifications.permission {
        case .unknown, .allowed: EmptyView()
        case .notAsked:
            Section {
                LabeledContent("Notifications are not allowed yet.") {
                    Button("Allow…") { Task { await notifications.ask() } }
                }
            }
        case .refused:
            Section {
                row("Notifications are turned off for this app.") {
                    let id = Bundle.main.bundleIdentifier ?? ""
                    let page = "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(id)"
                    if let url = URL(string: page) { NSWorkspace.shared.open(url) }
                }
            }
        }
    }

    private func row(_ text: LocalizedStringKey, open: @escaping () -> Void) -> some View {
        LabeledContent(text) { Button("Open System Settings", action: open) }
    }

    private func refresh() async {
        app.loginItem.refresh()
        await app.notifications?.refresh()
    }
}

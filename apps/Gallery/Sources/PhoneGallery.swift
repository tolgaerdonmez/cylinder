#if os(iOS)
@testable import ApproverUI
import SwiftUI

@main
struct Gallery: App {
    @State private var shot: Shot?

    var body: some Scene {
        WindowGroup {
            Group {
                if let shot, UserDefaults.standard.string(forKey: "screen") == "paste" {
                    PairingView(session: shot.session, reason: .fresh, deviceName: "phone")
                        .pasting("cylinder-approver://pair?v=1&hub=https%3A%2F%2Fmac.example-tailnet.ts.net%3A8443&offer=pr_gxqh740hrbwu4lg2rxk4")
                } else if let shot {
                    PhoneView(session: shot.session, navigation: shot.navigation, deviceName: "phone") { _ in
                        Text(verbatim: "The camera")
                    }
                    .defaultScrollAnchor(UserDefaults.standard.bool(forKey: "end") || shot.atEnd ? .bottom : .top)
                    .environment(\.approverClock, shot.clock)
                } else {
                    Text(verbatim: "No such screen. Names: \(Shot.names.joined(separator: ", "))")
                }
            }
            .task { shot = await Shot.fromArguments() }
        }
    }
}
#endif

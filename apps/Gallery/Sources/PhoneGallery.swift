#if os(iOS)
import ApproverUI
import SwiftUI

@main
struct Gallery: App {
    @State private var shot: Shot?

    var body: some Scene {
        WindowGroup {
            Group {
                if let part = shot?.part {
                    part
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

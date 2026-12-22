#if os(iOS)
import ApproverCore
import SwiftUI

/// The whole iPhone app: the gate, four tabs, the settings.
public struct PhoneView<Scanner: View>: View {
    private let session: any SessionProviding
    @Bindable private var navigation: ApproverNavigation
    private let deviceName: String
    private let scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?

    /// - Parameters:
    ///   - deviceName: `UIDevice.current.name`, the start of the name to pair under.
    ///   - scanner: looks for a QR code and calls `found` with its text. `nil`: only pasting.
    public init(
        session: any SessionProviding, navigation: ApproverNavigation, deviceName: String,
        scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?
    ) {
        self.session = session
        self.navigation = navigation
        self.deviceName = deviceName
        self.scanner = scanner
    }

    public var body: some View {
        SessionGate(session: session, deviceName: deviceName, scanner: scanner) {
            TabView(selection: $navigation.place) {
                tab(.requests) { RequestsView(session: session, navigation: navigation) }
                    .badge(session.badge)
                tab(.access) { AccessView(session: session, navigation: navigation) }
                tab(.activity) { ActivityView(session: session, navigation: navigation) }
                tab(.boxes) { BoxesView(session: session, navigation: navigation) }
            }
            .tabBarMinimizeBehavior(.onScrollDown)
            .sheet(isPresented: $navigation.showsSettings) {
                NavigationStack {
                    SettingsView(session: session)
                        .toolbar {
                            ToolbarItem(placement: .confirmationAction) {
                                Button("Done") { navigation.showsSettings = false }
                            }
                        }
                }
            }
        }
        .alreadyPairedAlert(navigation)
    }

    private func tab(_ place: ApproverNavigation.Place, @ViewBuilder _ content: @escaping () -> some View)
        -> some TabContent<ApproverNavigation.Place>
    {
        Tab(place.title, systemImage: place.symbol, value: place) {
            NavigationStack(path: $navigation[path: place]) {
                content()
                    .toolbar {
                        if place == .requests {
                            ToolbarItem(placement: .topBarTrailing) {
                                Button("Settings", systemImage: "gearshape") { navigation.showsSettings = true }
                            }
                        }
                    }
                    .approverPages(session, navigation)
            }
        }
    }
}

extension PhoneView where Scanner == EmptyView {
    /// Without a camera.
    public init(session: any SessionProviding, navigation: ApproverNavigation, deviceName: String) {
        self.init(session: session, navigation: navigation, deviceName: deviceName, scanner: nil)
    }
}
#endif

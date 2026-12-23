#if os(macOS)
import ApproverCore
import SwiftUI

extension View {
    /// The pages behind the rows of a list.
    func approverPages(
        _ session: any SessionProviding, _ navigation: ApproverNavigation, admin: (any DeviceAdminProviding)? = nil
    ) -> some View {
        navigationDestination(for: ApproverRoute.self) { route in
            switch route {
            case .request(let id):
                RequestView(session: session, requestID: id, openGrant: { navigation.open(.grant($0)) })
            case .grant(let reference): GrantView(session: session, reference: reference)
            case .automatic(let profile): AutomaticView(session: session, navigation: navigation, profile: profile)
            case .rollup(let rollup): RollupView(session: session, rollup: rollup)
            case .box(let name): BoxView(session: session, name: name)
            case .device(let id): DeviceView(session: session, admin: admin, id: id)
            }
        }
    }
}
#endif

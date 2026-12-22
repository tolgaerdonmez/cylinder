import ApproverCore
import SwiftUI

/// Shows the app only on a paired device, and else what is in the way.
public struct SessionGate<Scanner: View, Content: View>: View {
    private let session: any SessionProviding
    private let deviceName: String
    private let scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?
    private let content: Content

    public init(
        session: any SessionProviding, deviceName: String,
        scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?, @ViewBuilder content: () -> Content
    ) {
        self.session = session
        self.deviceName = deviceName
        self.scanner = scanner
        self.content = content()
    }

    public var body: some View {
        switch session.phase {
        case .starting:
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity).frame(minHeight: 200)
        case .unpaired(let reason):
            PairingView(session: session, reason: reason, deviceName: deviceName, scanner: scanner)
        case .paired: content
        case .keysUnavailable(let error):
            VStack(alignment: .leading, spacing: 12) {
                Image(systemName: error.isLocked ? "lock.fill" : "key.slash").font(.system(.largeTitle))
                    .foregroundStyle(.secondary).accessibilityHidden(true)
                Text(error.isLocked ? "Unlock this device" : "The keys cannot be read now").font(.title2.weight(.semibold))
                Text(
                    error.isLocked
                        ? "Its key store is locked, so the app cannot know whether it is paired. Nothing is lost."
                        : "Whether this device is paired is not known. Nothing was deleted. Try again in a moment."
                )
                .foregroundStyle(.secondary)
                AsyncButton("Try again") { await session.start() }.buttonStyle(.glassProminent).controlSize(.large)
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(Metrics.pad)
            .frame(maxWidth: 440, maxHeight: .infinity, alignment: .center)
            .frame(maxWidth: .infinity)
        }
    }
}

extension View {
    /// A pairing link was opened, but this device is paired.
    func alreadyPairedAlert(_ navigation: ApproverNavigation) -> some View {
        alert(
            "This device is already paired",
            isPresented: Binding { navigation.showsAlreadyPaired } set: { navigation.showsAlreadyPaired = $0 }
        ) {
            Button("OK") {}
        } message: {
            Text("The link was not used and nothing was sent. To pair with another hub, unpair this device under Boxes first.")
        }
    }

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

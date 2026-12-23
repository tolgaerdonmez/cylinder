#if os(iOS)
@testable import ApproverUI
import SwiftUI

@main
struct Gallery: App {
    @State private var shown: Shown?

    /// A shot in the phone's app.
    @MainActor struct Shown {
        let shot: Shot
        let deck: Deck
        let navigation = PhoneNavigation()

        @MainActor init(_ shot: Shot) {
            self.shot = shot
            deck = Deck(session: shot.session)
            if let id = shot.navigation.panelRequest { deck.show(id) }
            if let pages = shot.pages { navigation.open(pages) }
        }

        /// `-drag <points>` or `-left <points>` pulls the top card and keeps it there, `-done approve` or
        /// `deny` answers it.
        @MainActor func play() async {
            let options = UserDefaults.standard
            try? await Task.sleep(for: .seconds(1.2))
            if options.object(forKey: "drag") != nil { deck.drag(options.double(forKey: "drag")) }
            if options.object(forKey: "left") != nil { deck.drag(-options.double(forKey: "left")) }
            if options.string(forKey: "done") == "approve" { deck.approve(isHeld: true) }
            if options.string(forKey: "done") == "deny" { deck.deny() }
        }
    }

    var body: some Scene {
        WindowGroup {
            Group {
                if let shown, UserDefaults.standard.string(forKey: "screen") == "paste" {
                    PairingView(session: shown.shot.session, reason: .fresh, deviceName: "phone")
                        .pasting("cylinder-approver://pair?v=1&hub=https%3A%2F%2Fmac.example-tailnet.ts.net%3A8443&offer=pr_gxqh740hrbwu4lg2rxk4")
                        .tint(.primary)
                } else if let shown {
                    PhoneView(deck: shown.deck, navigation: shown.navigation, deviceName: "phone") { _ in
                        Text(verbatim: "The camera")
                    }
                    .defaultScrollAnchor(UserDefaults.standard.bool(forKey: "end") ? .bottom : .top)
                    .environment(\.approverClock, shown.shot.clock)
                    .task { await shown.play() }
                } else {
                    Text(verbatim: "No such screen. Names: \(Shot.names.joined(separator: ", "))")
                }
            }
            .task { shown = await Shot.fromArguments().map(Shown.init) }
        }
    }
}
#endif

#if os(iOS)
import ApproverCore
import SwiftUI

/// The whole iPhone app: the pairing, the deck, and the pages over it.
public struct PhoneView<Scanner: View>: View {
    private let deck: Deck
    @Bindable private var navigation: PhoneNavigation
    private let deviceName: String
    private let scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?

    /// - Parameters:
    ///   - deviceName: `UIDevice.current.name`, the start of the name to pair under.
    ///   - scanner: looks for a QR code and calls `found` with its text. `nil`: only pasting.
    public init(
        deck: Deck, navigation: PhoneNavigation, deviceName: String,
        scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?
    ) {
        self.deck = deck
        self.navigation = navigation
        self.deviceName = deviceName
        self.scanner = scanner
    }

    public var body: some View {
        SessionGate(session: deck.session, deviceName: deviceName, scanner: scanner) {
            NavigationStack {
                DeckView(deck: deck)
                    // For VoiceOver and the back menu; what is seen is `WaitingTitle`.
                    .navigationTitle(deck.count == 0 ? "Requests" : "\(deck.count) waiting")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .principal) { WaitingTitle(deck: deck) }
                        ToolbarItem(placement: .topBarTrailing) {
                            AccessButton(session: deck.session) { navigation.open() }
                        }
                    }
            }
            .onChange(of: navigation.showsPages, initial: true) { deck.isShown = !navigation.showsPages }
            .onDisappear { deck.isShown = false }
            .sheet(isPresented: $navigation.showsPages) {
                PhonePages(deck: deck, navigation: navigation).tint(.primary)
            }
        }
        .tint(.primary)
        .alreadyPairedAlert($navigation.showsAlreadyPaired, place: "in the settings, under the key,")
    }
}

extension PhoneView where Scanner == EmptyView {
    /// Without a camera.
    public init(deck: Deck, navigation: PhoneNavigation, deviceName: String) {
        self.init(deck: deck, navigation: navigation, deviceName: deviceName, scanner: nil)
    }
}
#endif

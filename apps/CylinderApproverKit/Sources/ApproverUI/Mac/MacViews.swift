#if os(macOS)
import ApproverCore
import SwiftUI

/// The menu bar item: the symbol alone when nothing waits, the count when something does, and another,
/// filled symbol when a dangerous request is among it.
public struct MenuBarLabel: View {
    private let state: MenuBarState
    private let symbol: Image
    private let strongSymbol: Image

    /// The app passes its own template images, which are in its catalog. Without them: system symbols.
    public init(_ state: MenuBarState, symbol: Image? = nil, strongSymbol: Image? = nil) {
        self.state = state
        self.symbol = symbol ?? Image(systemName: "shield")
        self.strongSymbol = strongSymbol ?? Image(systemName: "exclamationmark.shield.fill")
    }

    public var body: some View {
        HStack(spacing: 4) {
            state.hasDangerous ? strongSymbol : symbol
            if state.pending > 0 { Text(verbatim: "\(state.pending)") }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.spoken(state))
    }

    /// What VoiceOver says. A menu bar item hides the text of its content, so its button needs it too.
    public static func spoken(_ state: MenuBarState) -> String {
        let waiting =
            switch (state.pending, state.hasDangerous) {
            case (0, _): "nothing waits"
            case (1, true): "1 high-risk request waiting"
            case (let count, true): "\(count) requests waiting, at least one of them high-risk"
            case (let count, false): "\(Wording.count(count, "request")) waiting"
            }
        return "Cylinder Approver, \(waiting)"
    }
}

/// The content of the menu bar panel. It sets its own size: a list, and twice as wide with a request open.
public struct PanelView: View {
    private let session: any SessionProviding
    @Bindable private var navigation: ApproverNavigation
    private let isOpen: Bool
    private let maxHeight: CGFloat
    private let openWindow: (ApproverNavigation.Place) -> Void
    private let openSettings: () -> Void
    private let quit: () -> Void

    /// - Parameters:
    ///   - isOpen: whether the panel is on screen, a Touch ID prompt over it included. Approve is off
    ///     while it is `false`.
    ///   - maxHeight: the most height for its scrolling part, for example 70 % of the screen.
    ///   - openWindow: opens the window (`WindowView`). `navigation` already points at the right page.
    public init(
        session: any SessionProviding, navigation: ApproverNavigation, isOpen: Bool = true, maxHeight: CGFloat = 600,
        openWindow: @escaping (ApproverNavigation.Place) -> Void, openSettings: @escaping () -> Void,
        quit: @escaping () -> Void
    ) {
        self.session = session
        self.navigation = navigation
        self.isOpen = isOpen
        self.maxHeight = maxHeight
        self.openWindow = openWindow
        self.openSettings = openSettings
        self.quit = quit
    }

    public static let width: CGFloat = 370
    public static let requestWidth: CGFloat = 720

    private var isPaired: Bool { if case .paired = session.phase { true } else { false } }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if isPaired, let id = navigation.panelRequest {
                requestHeader(id)
                RequestView(
                    session: session, requestID: id, isVisible: isOpen,
                    openGrant: { grant in
                        navigation.panelRequest = nil
                        go(.grant(grant), .access)
                    }, close: { navigation.panelRequest = nil })
            } else if isPaired {
                header
                FittedScroll(maxHeight: maxHeight) {
                    RequestsList(
                        session: session, isPanel: true, openRequest: { navigation.panelRequest = $0 },
                        openRoute: { go($0, .access) }, openAccess: { goTo(.access) }, openActivity: { goTo(.activity) })
                }
                footer
            } else {
                Text("cylinder").font(.headline).padding(.horizontal, Metrics.pad).padding(.top, 14)
                SessionGate<EmptyView, EmptyView>(
                    session: session, deviceName: Host.current().localizedName ?? "Mac", scanner: nil
                ) { EmptyView() }
                .frame(height: min(520, maxHeight))
                footer
            }
        }
        .frame(width: isPaired && navigation.panelRequest != nil ? Self.requestWidth : Self.width, alignment: .topLeading)
        .environment(\.panelHeight, max(200, maxHeight - 120))
        .alreadyPairedAlert($navigation.showsAlreadyPaired, place: "under Boxes")
    }

    private func go(_ route: ApproverRoute, _ place: ApproverNavigation.Place) {
        navigation.open(route)
        openWindow(place)
    }
    private func goTo(_ place: ApproverNavigation.Place) {
        navigation.follow(to: place)
        openWindow(place)
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline) {
            Text("cylinder").font(.headline).accessibilityAddTraits(.isHeader)
            Spacer()
            ConnectionLine(session: session, isShort: true)
        }
        .padding(.horizontal, Metrics.pad).padding(.top, 14).padding(.bottom, 10)
    }

    private func requestHeader(_ id: String) -> some View {
        let requests = session.pending.requests
        let index = requests.firstIndex { $0.id == id }
        return ZStack {
            Text(verbatim: RequestPage.title(index.map { requests[$0] })).font(.headline)
                .accessibilityAddTraits(.isHeader)
            HStack {
                Button { navigation.panelRequest = nil } label: {
                    Label("Requests", systemImage: "chevron.left").font(.body.weight(.medium))
                }
                .buttonStyle(.plain).foregroundStyle(.tint)
                .keyboardShortcut(.cancelAction)
                Spacer()
                if let index, requests.count > 1 {
                    Text(verbatim: "\(index + 1) of \(requests.count)").font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.horizontal, Metrics.pad).padding(.top, 14).padding(.bottom, 10)
    }

    private var footer: some View {
        VStack(spacing: 0) {
            Divider()
            HStack {
                if isPaired {
                    Button("Activity") { goTo(.activity) }
                    Spacer()
                    Button("Access") { goTo(.access) }
                    Spacer()
                    Button("Devices") { goTo(.boxes) }
                    Spacer()
                    Button("Settings") { openSettings() }
                }
                Spacer()
                Button("Quit") { quit() }
            }
            .buttonStyle(.plain).font(.subheadline).foregroundStyle(.secondary)
            .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
        }
    }
}

/// The Mac window: the four places in a sidebar.
public struct WindowView: View {
    private let session: any SessionProviding
    @Bindable private var navigation: ApproverNavigation
    private let admin: (any DeviceAdminProviding)?

    /// `admin`: `DeviceAdmins.live()`, kept by the app.
    public init(session: any SessionProviding, navigation: ApproverNavigation, admin: (any DeviceAdminProviding)?) {
        self.session = session
        self.navigation = navigation
        self.admin = admin
    }

    public var body: some View {
        SessionGate<EmptyView, _>(
            session: session, deviceName: Host.current().localizedName ?? "Mac", scanner: nil
        ) {
            NavigationSplitView {
                List(selection: place) {
                    ForEach(ApproverNavigation.Place.allCases) { place in
                        Label(place == .boxes ? "Boxes and devices" : place.title, systemImage: place.symbol)
                            .badge(place == .requests ? session.menuBar.pending : 0)
                            .tag(place)
                    }
                }
                .navigationSplitViewColumnWidth(min: 170, ideal: 190)
            } detail: {
                NavigationStack(path: $navigation[path: navigation.place]) {
                    Group {
                        switch navigation.place {
                        case .requests: RequestsView(session: session, navigation: navigation)
                        case .access: AccessView(session: session, navigation: navigation)
                        case .activity: ActivityView(session: session, navigation: navigation)
                        case .boxes: BoxesView(session: session, navigation: navigation, admin: admin)
                        }
                    }
                    .approverPages(session, navigation, admin: admin)
                }
                .id(navigation.place)
            }
        }
        .frame(minWidth: 780, minHeight: 480)
        .alreadyPairedAlert($navigation.showsAlreadyPaired, place: "under Boxes")
    }

    private var place: Binding<ApproverNavigation.Place?> {
        Binding { navigation.place } set: { if let new = $0 { navigation.place = new } }
    }
}
#endif

// What the two apps use of ApproverUI. The views are built on the protocols of ApproverCore, run on
// `FixtureSession` as well as on the real session, and hold no state that decides anything.
//
//   iPhone   PhoneView(session, navigation, scanner)          the whole app: tabs, pages, settings, pairing
//   Mac      PanelView(session, navigation, isOpen, …)        the content of the menu bar panel
//            WindowView(session, navigation, admin)           the window with the sidebar
//            SettingsView(session) { … }                      the Settings scene
//            MenuBarLabel(state)                              the menu bar item
//   both     ApproverNavigation, which follows links; the single screens, for other arrangements
//
// Show `AgentText` with `AgentTextView` and nothing else.
import ApprovalProtocol
import ApproverCore
import HubClient
import Observation
import SwiftUI

/// A page inside one of the places.
public enum ApproverRoute: Hashable, Sendable {
    case request(id: String)
    case grant(GrantRef)
    /// The automatic grants of one profile.
    case automatic(profile: String?)
    case rollup(ActivityRollupModel)
    case box(name: String)
    case device(id: String)
}

/// Where the owner is. One object per app, held by the app itself.
@MainActor
@Observable
public final class ApproverNavigation {
    /// The tabs of the iPhone app and the sidebar of the Mac window.
    public enum Place: String, Hashable, Sendable, CaseIterable, Identifiable {
        case requests, access, activity, boxes
        public var id: String { rawValue }
    }

    public var place: Place
    /// The request that is open in the Mac panel. `nil`: the panel shows the list.
    public var panelRequest: String?
    public var showsSettings = false
    /// A pairing link was opened on a paired device. The views say so.
    public var showsAlreadyPaired = false
    private var paths: [Place: [ApproverRoute]] = [:]

    public init(place: Place = .requests) { self.place = place }

    public subscript(path place: Place) -> [ApproverRoute] {
        get { paths[place] ?? [] }
        set { paths[place] = newValue }
    }

    /// The request on screen in the tabs or the window.
    public var openRequest: String? {
        if place == .requests, case .request(let id)? = paths[.requests]?.last { id } else { nil }
    }

    /// Goes to a page, in the place it belongs to.
    public func open(_ route: ApproverRoute) {
        switch route {
        case .request: go(to: .requests, [route])
        case .grant, .automatic: go(to: .access, [route])
        case .rollup: go(to: .activity, [route])
        case .box, .device: go(to: .boxes, [route])
        }
    }

    /// Where a link or a notification leads: the result of `SessionProviding.open`. In the Mac app this
    /// moves the window; to use the panel, set `panelRequest`.
    public func follow(_ route: LaunchRoute) {
        switch route {
        case .request(let id): open(.request(id: id))
        case .pending: go(to: .requests, [])
        // The views show the pairing by themselves.
        case .pairing: showsSettings = false
        case .alreadyPaired: showsAlreadyPaired = true
        }
    }

    private func go(to place: Place, _ path: [ApproverRoute]) {
        showsSettings = false
        self.place = place
        paths[place] = path
    }
}

extension ApproverNavigation.Place {
    public var title: String {
        switch self {
        case .requests: "Requests"
        case .access: "Access"
        case .activity: "Activity"
        case .boxes: "Boxes"
        }
    }

    public var symbol: String {
        switch self {
        case .requests: "tray.full"
        case .access: "key"
        case .activity: "clock"
        case .boxes: "server.rack"
        }
    }
}

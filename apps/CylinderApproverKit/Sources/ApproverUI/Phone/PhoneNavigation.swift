import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

/// A page over the deck.
enum PhonePage: Hashable {
    case grant(GrantRef)
    /// The automatic grants.
    case automatic
    /// Requests that are over.
    case earlier
    case activity
    case machines
    case settings
}

/// Where the owner is in the iPhone app. One per app, held by the app itself.
@MainActor @Observable
public final class PhoneNavigation {
    /// The pages over the deck: who has access, and what is looked up there.
    var showsPages = false
    var path: [PhonePage] = []
    /// A pairing link was opened on a paired device. The app says so.
    var showsAlreadyPaired = false

    public init() {}

    /// The deck is what is on screen, so a new request is seen there by itself.
    public var showsDeck: Bool { !showsPages }

    /// Where a link or a notification leads: the result of `SessionProviding.open`. It decides nothing.
    public func follow(_ route: LaunchRoute, _ deck: Deck) {
        switch route {
        case .request(let id):
            showsPages = false
            deck.show(id)
        case .pending, .pairing: showsPages = false
        case .alreadyPaired: showsAlreadyPaired = true
        }
    }

    func open(_ pages: [PhonePage] = []) {
        path = pages
        showsPages = true
    }
}

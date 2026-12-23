#if os(macOS)
import Foundation

/// Small things that are a matter of the owner's taste, in one place.
enum Choices {
    /// How long a no can be taken back.
    static let undo: Duration = .seconds(6)
    /// With less than this a request says how long it still waits. `.infinity`: always.
    static let saysTimeBelow = TimeInterval.infinity
    /// Under the pointer a closed line has a "Deny". A yes is only on an open request.
    static let deniesFromTheLine = true
    /// A request that is longer than the panel has no yes before its end was in view.
    static let readsToTheEnd = true
    /// A closed line has the sign also when only the machine speaks against a yes. The open request says
    /// that in any case.
    static let signsForTheMachine = true
}
#endif

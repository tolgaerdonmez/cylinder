#if os(macOS)
import Foundation

/// Small things that are a matter of the owner's taste, in one place.
enum Choices {
    /// How long a no can be taken back.
    static let undo: Duration = .seconds(8)
    /// With less than this a closed line says how long its request still waits. `.infinity`: always.
    static let saysTimeBelow: TimeInterval = 10 * 60
    /// A request that is longer than the panel has no yes before its end was in view.
    static let readsToTheEnd = true
    /// A closed line has the sign also when only the machine speaks against a yes. The open request says
    /// that in any case.
    static let signsForTheMachine = false
}
#endif

// What `AgentText` shows of a text an agent wrote. A box already refuses most of what is handled
// here; a hub's list rows, which nobody signed, carry agent text as well.
import Foundation

enum AgentTextImplementation {
    /// More marks than any script needs on one letter. A pile of them would paint over the lines
    /// above and below, which are cylinder's.
    private static let mostMarks = 4

    /// One line. Characters stay as they are, markup included, except that
    /// - line breaks, control and direction characters become spaces, and spaces in a row become one,
    /// - other invisible format characters are dropped, but not the joiners that emoji and some
    ///   scripts need.
    static func display(_ raw: String) -> String {
        var out = String.UnicodeScalarView()
        var marks = 0
        var spaceWaits = false
        for scalar in raw.unicodeScalars {
            if scalar.breaksLine || scalar.isBidiControl || scalar.properties.isWhitespace {
                spaceWaits = !out.isEmpty
                continue
            }
            switch scalar.properties.generalCategory {
            case .format where scalar.value != 0x200C && scalar.value != 0x200D:
                continue
            case .nonspacingMark, .enclosingMark:
                marks += 1
                if marks > mostMarks { continue }
            default:
                marks = 0
            }
            if spaceWaits { out.append(" ") }
            spaceWaits = false
            out.append(scalar)
        }
        return String(out)
    }
}

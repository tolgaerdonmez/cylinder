// How a command an agent named is shown: exactly, with the border of every argument visible.
import Foundation

/// The program and arguments an agent says it wants to run. Nobody checks that it runs them. Show it
/// whole with `Text(verbatim:)`, in a monospaced face and marked as the agent's words.
public struct AgentCommand: Hashable, Sendable {
    /// As they were signed, or as the hub reports them. Not for display.
    public let raw: [String]
    /// One text for each argument, the program first, to show each on its own. Quoted like in a shell
    /// unless it is only plain ASCII: `rm "a b"` gives `rm` and `'a b'`, an empty argument `''`.
    /// What could not be seen or would change its surroundings is an escape: `$'a\u200b'`.
    public let arguments: [String]
    /// All of them in one line.
    public var text: String { arguments.joined(separator: " ") }

    public init(_ raw: [String]) {
        self.raw = raw
        arguments = raw.map(Self.display)
    }

    private static let plain = Set(
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-./:=@%+,".unicodeScalars)
    /// More marks than any script needs on one letter.
    private static let mostMarks = 4

    private static func display(_ argument: String) -> String {
        let scalars = argument.unicodeScalars
        if !scalars.isEmpty, scalars.allSatisfy(plain.contains) { return argument }
        // A mark at the start would sit on the quote before it, and one after an escape on that.
        var marks = mostMarks
        let hidden = scalars.map { scalar in
            marks = isMark(scalar) ? marks + 1 : 0
            guard marks > mostMarks || cannotBeSeen(scalar) else { return false }
            marks = mostMarks
            return true
        }
        guard hidden.contains(true) else {
            return isolated("'" + argument.replacing("'", with: #"'\''"#) + "'", scalars)
        }
        let text = zip(scalars, hidden).map { scalar, isHidden in
            isHidden ? escape(scalar) : scalar == "\\" || scalar == "'" ? "\\\(scalar)" : String(scalar)
        }
        return isolated("$'" + text.joined() + "'", scalars)
    }

    /// Letters that run from right to left would otherwise move the quotes and the arguments around
    /// them. The two characters keep them inside, and say nothing by themselves.
    private static func isolated(_ text: String, _ scalars: String.UnicodeScalarView) -> String {
        scalars.allSatisfy(\.isASCII) ? text : "\u{2066}\(text)\u{2069}"
    }

    private static func isMark(_ scalar: Unicode.Scalar) -> Bool {
        [.nonspacingMark, .enclosingMark, .spacingMark].contains(scalar.properties.generalCategory)
    }

    /// Everything that is no visible character, and every space that is not the usual one.
    private static func cannotBeSeen(_ scalar: Unicode.Scalar) -> Bool {
        // The braille pattern without a dot is a symbol by its category.
        if scalar == " " || scalar.value == 0x2800 { return scalar != " " }
        if scalar.breaksLine || scalar.isBidiControl || scalar.properties.isWhitespace
            || scalar.properties.isDefaultIgnorableCodePoint
        {
            return true
        }
        return [.format, .unassigned, .privateUse, .surrogate].contains(scalar.properties.generalCategory)
    }

    private static func escape(_ scalar: Unicode.Scalar) -> String {
        let hex = String(scalar.value, radix: 16)
        let length = scalar.value > 0xFFFF ? 8 : 4
        return (length == 8 ? "\\U" : "\\u") + String(repeating: "0", count: length - hex.count) + hex
    }
}

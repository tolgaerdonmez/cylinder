// The text rules of contract section 3. The box's code has the same ones in `keys.rs`.
import Foundation

extension String {
    /// Byte for byte the same. Swift's `==` also calls `K` and the Kelvin sign equal, which a box
    /// does not. Use this wherever a name, an id or a key decides something.
    func isExactly(_ other: String) -> Bool { utf8.elementsEqual(other.utf8) }

    /// One line that reads in the order it is written: no control characters, line separators or
    /// bidirectional control characters. Right-to-left letters are fine.
    var isPlainLine: Bool { !unicodeScalars.contains { $0.breaksLine || $0.isBidiControl } }

    /// Nothing in it can be seen.
    var isBlank: Bool {
        unicodeScalars.allSatisfy { scalar in
            switch scalar.value {
            case 0x200B...0x200F, 0x2060, 0xFEFF: true
            default: scalar.properties.isWhitespace || scalar.properties.generalCategory == .control
            }
        }
    }

    /// Exactly `length` lowercase hex characters.
    func isHex(_ length: Int) -> Bool {
        utf8.count == length && utf8.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }
    }

    /// `sha256:` and 64 hex digits.
    var isDigest: Bool {
        let mark = "sha256:".utf8
        return utf8.starts(with: mark) && String(decoding: utf8.dropFirst(mark.count), as: UTF8.self).isHex(64)
    }

    /// `prefix` and 1 to 64 lowercase letters or digits. Ids travel in paths and in signed lines.
    func isID(_ prefix: String) -> Bool {
        let bytes = Array(utf8)
        let rest = bytes.dropFirst(prefix.utf8.count)
        return bytes.starts(with: prefix.utf8) && (1...64).contains(rest.count)
            && rest.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x7A).contains($0) }
    }
}

extension Unicode.Scalar {
    var breaksLine: Bool {
        properties.generalCategory == .control || value == 0x2028 || value == 0x2029
    }

    var isBidiControl: Bool {
        switch value {
        case 0x061C, 0x200E, 0x200F, 0x202A...0x202E, 0x2066...0x2069: true
        default: false
        }
    }
}

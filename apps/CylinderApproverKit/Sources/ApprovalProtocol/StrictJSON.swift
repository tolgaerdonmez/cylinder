// A JSON reader that refuses what `serde_json` refuses in the box's code.
//
// Foundation's decoder is not used for signed bodies. It reads `1.0` and `1e2` as integers, takes
// one of two fields with the same name, and with the snake case strategy reads `createdAt` as
// `created_at`. The owner would then decide about something else than the box signed.
import Foundation

enum JSONValue: Hashable {
    case null
    case bool(Bool)
    /// Written as an integer that fits.
    case integer(Int64)
    /// Any other number: a fraction, an exponent, `-0`, or an integer that does not fit.
    case otherNumber
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    /// Reads exactly one JSON value.
    static func parse(_ data: Data) throws(Refusal) -> JSONValue {
        // Checked once here, so that every string below is valid.
        guard String(validating: data, as: UTF8.self) != nil else { throw .malformed("not UTF-8") }
        var parser = JSONParser(bytes: [UInt8](data))
        return try parser.document()
    }

    /// Whether every string and field name in it is one plain line.
    var isPlainText: Bool {
        switch self {
        case .string(let text): text.isPlainLine
        case .array(let items): items.allSatisfy(\.isPlainText)
        case .object(let members): members.allSatisfy { $0.key.isPlainLine && $0.value.isPlainText }
        case .null, .bool, .integer, .otherNumber: true
        }
    }
}

private struct JSONParser {
    /// `serde_json` stops at the same depth.
    static let deepest = 127

    let bytes: [UInt8]
    var position = 0

    init(bytes: [UInt8]) { self.bytes = bytes }

    private var next: UInt8? { position < bytes.count ? bytes[position] : nil }

    private func bad(_ what: String) -> Refusal { .malformed("\(what) at byte \(position)") }

    mutating func document() throws(Refusal) -> JSONValue {
        let result = try value(depth: 0)
        skipSpace()
        guard next == nil else { throw bad("text after the value") }
        return result
    }

    private mutating func skipSpace() {
        while let byte = next, byte == 0x20 || byte == 0x0A || byte == 0x0D || byte == 0x09 { position += 1 }
    }

    private mutating func take(_ byte: UInt8) -> Bool {
        guard next == byte else { return false }
        position += 1
        return true
    }

    private mutating func value(depth: Int) throws(Refusal) -> JSONValue {
        skipSpace()
        switch next {
        case UInt8(ascii: "{"): return try object(depth: depth + 1)
        case UInt8(ascii: "["): return try array(depth: depth + 1)
        case UInt8(ascii: "\""): return .string(try string())
        case UInt8(ascii: "t"): return try word("true", .bool(true))
        case UInt8(ascii: "f"): return try word("false", .bool(false))
        case UInt8(ascii: "n"): return try word("null", .null)
        default: return try number()
        }
    }

    private mutating func word(_ text: StaticString, _ value: JSONValue) throws(Refusal) -> JSONValue {
        for byte in text.description.utf8 where !take(byte) { throw bad("unknown word") }
        return value
    }

    private mutating func object(depth: Int) throws(Refusal) -> JSONValue {
        guard depth <= Self.deepest else { throw bad("nested too deep") }
        position += 1
        var members: [String: JSONValue] = [:]
        skipSpace()
        if take(UInt8(ascii: "}")) { return .object(members) }
        while true {
            skipSpace()
            guard next == UInt8(ascii: "\"") else { throw bad("expected a field name") }
            let name = try string()
            skipSpace()
            guard take(UInt8(ascii: ":")) else { throw bad("expected a colon") }
            let member = try value(depth: depth)
            // Also for fields nobody knows: a signed body never needs one twice.
            guard members.updateValue(member, forKey: name) == nil else { throw bad("a repeated field") }
            skipSpace()
            if take(UInt8(ascii: "}")) { return .object(members) }
            guard take(UInt8(ascii: ",")) else { throw bad("expected a comma") }
        }
    }

    private mutating func array(depth: Int) throws(Refusal) -> JSONValue {
        guard depth <= Self.deepest else { throw bad("nested too deep") }
        position += 1
        var items: [JSONValue] = []
        skipSpace()
        if take(UInt8(ascii: "]")) { return .array(items) }
        while true {
            items.append(try value(depth: depth))
            skipSpace()
            if take(UInt8(ascii: "]")) { return .array(items) }
            guard take(UInt8(ascii: ",")) else { throw bad("expected a comma") }
        }
    }

    private mutating func digits() throws(Refusal) {
        let start = position
        while let byte = next, (0x30...0x39).contains(byte) { position += 1 }
        guard position > start else { throw bad("expected a digit") }
    }

    private mutating func number() throws(Refusal) -> JSONValue {
        let start = position
        let negative = take(UInt8(ascii: "-"))
        if !take(UInt8(ascii: "0")) {
            try digits()
        } else if let byte = next, (0x30...0x39).contains(byte) {
            throw bad("a leading zero")
        }
        var isInteger = true
        if take(UInt8(ascii: ".")) {
            isInteger = false
            try digits()
        }
        if take(UInt8(ascii: "e")) || take(UInt8(ascii: "E")) {
            isInteger = false
            if !take(UInt8(ascii: "+")) { _ = take(UInt8(ascii: "-")) }
            try digits()
        }
        let text = String(decoding: bytes[start..<position], as: UTF8.self)
        if isInteger, let integer = Int64(text), !(negative && integer == 0) { return .integer(integer) }
        guard let double = Double(text), double.isFinite else { throw bad("a number out of range") }
        return .otherNumber
    }

    private mutating func string() throws(Refusal) -> String {
        position += 1
        var out: [UInt8] = []
        while let byte = next {
            position += 1
            switch byte {
            case UInt8(ascii: "\""): return String(decoding: out, as: UTF8.self)
            case UInt8(ascii: "\\"): out.append(contentsOf: String(try escape()).utf8)
            case 0..<0x20: throw bad("a control character in a string")
            default: out.append(byte)
            }
        }
        throw bad("an open string")
    }

    private mutating func escape() throws(Refusal) -> Unicode.Scalar {
        guard let byte = next else { throw bad("an open string") }
        position += 1
        switch byte {
        case UInt8(ascii: "\""), UInt8(ascii: "\\"), UInt8(ascii: "/"): return Unicode.Scalar(byte)
        case UInt8(ascii: "b"): return "\u{8}"
        case UInt8(ascii: "f"): return "\u{C}"
        case UInt8(ascii: "n"): return "\n"
        case UInt8(ascii: "r"): return "\r"
        case UInt8(ascii: "t"): return "\t"
        case UInt8(ascii: "u"):
            var code = try fourHex()
            if (0xD800..<0xDC00).contains(code) {
                guard take(UInt8(ascii: "\\")), take(UInt8(ascii: "u")) else { throw bad("half a surrogate pair") }
                let low = try fourHex()
                guard (0xDC00..<0xE000).contains(low) else { throw bad("half a surrogate pair") }
                code = 0x10000 + (code - 0xD800) << 10 + (low - 0xDC00)
            }
            guard let scalar = Unicode.Scalar(code) else { throw bad("half a surrogate pair") }
            return scalar
        default: throw bad("an unknown escape")
        }
    }

    private mutating func fourHex() throws(Refusal) -> UInt32 {
        var code: UInt32 = 0
        for _ in 0..<4 {
            guard let byte = next, let digit = hexDigit(byte) else { throw bad("a bad \\u escape") }
            position += 1
            code = code << 4 | UInt32(digit)
        }
        return code
    }
}

/// The value of an ASCII hex digit, either case.
func hexDigit(_ byte: UInt8) -> UInt8? {
    switch byte {
    case 0x30...0x39: byte - 0x30
    case 0x41...0x46: byte - 0x41 + 10
    case 0x61...0x66: byte - 0x61 + 10
    default: nil
    }
}

// MARK: - Reading fields

/// The fields of one JSON object. A field that is there with the wrong type is always refused.
struct JSONFields {
    private let members: [String: JSONValue]
    private let path: String

    init(_ value: JSONValue, _ path: String) throws(Refusal) {
        guard case .object(let members) = value else { throw .malformed("`\(path)` is not an object") }
        self.members = members
        self.path = path
    }

    private func bad(_ name: String, _ what: String) -> Refusal { .malformed("`\(path).\(name)` \(what)") }

    /// `nil` when the field is absent or `null`, which mean the same.
    func optional(_ name: String) -> JSONValue? {
        guard let value = members[name], value != .null else { return nil }
        return value
    }

    func required(_ name: String) throws(Refusal) -> JSONValue {
        guard let value = optional(name) else { throw bad(name, "is missing") }
        return value
    }

    /// Every string and field name, unknown fields included, is one plain line (contract section 3):
    /// the raw view shows them all.
    func requirePlainText(except left: String? = nil) throws(Refusal) {
        guard members.allSatisfy({ $0.key == left || $0.key.isPlainLine && $0.value.isPlainText }) else {
            throw .malformed("a control or direction character in a text of `\(path)`")
        }
    }

    func refuseUnknown(besides known: Set<String>) throws(Refusal) {
        if let name = members.keys.first(where: { !known.contains($0) }) { throw bad(name, "is not known") }
    }

    func string(_ name: String) throws(Refusal) -> String {
        guard case .string(let text) = try required(name) else { throw bad(name, "is not text") }
        return text
    }

    func optionalString(_ name: String) throws(Refusal) -> String? {
        optional(name) == nil ? nil : try string(name)
    }

    func integer(_ name: String) throws(Refusal) -> Int64 {
        guard case .integer(let number) = try required(name) else { throw bad(name, "is not an integer") }
        return number
    }

    /// An integer that is not negative.
    func count(_ name: String, upTo limit: Int64 = .max) throws(Refusal) -> Int {
        let number = try integer(name)
        guard (0...limit).contains(number) else { throw bad(name, "is out of range") }
        return Int(number)
    }

    func time(_ name: String) throws(Refusal) -> UnixMs { UnixMs(rawValue: try integer(name)) }

    func bool(_ name: String) throws(Refusal) -> Bool {
        guard case .bool(let flag) = try required(name) else { throw bad(name, "is not true or false") }
        return flag
    }

    func fields(_ name: String) throws(Refusal) -> JSONFields {
        try JSONFields(try required(name), "\(path).\(name)")
    }

    func array(_ name: String) throws(Refusal) -> [JSONValue] {
        guard case .array(let items) = try required(name) else { throw bad(name, "is not a list") }
        return items
    }

    func strings(_ name: String) throws(Refusal) -> [String] {
        var texts: [String] = []
        for item in try array(name) {
            guard case .string(let text) = item else { throw bad(name, "holds something else than text") }
            texts.append(text)
        }
        return texts
    }

    func objects(_ name: String) throws(Refusal) -> [JSONFields] {
        var objects: [JSONFields] = []
        for item in try array(name) { objects.append(try JSONFields(item, "\(path).\(name)")) }
        return objects
    }

    /// One of the codes this version knows. `nil` as `known` lets every code through.
    func code<Code: OpenCode>(_ name: String, _ known: [Code]?) throws(Refusal) -> Code {
        let code = Code(rawValue: try string(name))
        guard known?.contains(where: { $0.rawValue.isExactly(code.rawValue) }) ?? true else {
            throw bad(name, "has an unknown value")
        }
        return code
    }

    func key(_ name: String, _ algorithm: PublicKey.Algorithm) throws(Refusal) -> PublicKey {
        let key = PublicKey(try string(name))
        guard key.algorithm == algorithm, key.isWellFormed else { throw bad(name, "is not a good \(algorithm) key") }
        return key
    }

    func optionalKey(_ name: String, _ algorithm: PublicKey.Algorithm) throws(Refusal) -> PublicKey? {
        optional(name) == nil ? nil : try key(name, algorithm)
    }
}

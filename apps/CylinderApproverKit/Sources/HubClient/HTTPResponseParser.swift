import Foundation

/// Reads one HTTP/1.1 answer from bytes cut anywhere. Strict: an answer whose length is unclear is
/// an error, not a guess.
struct HTTPResponseParser {
    enum Part: Equatable {
        case head(status: Int, headers: [String: String])
        case body(Data)
        case end
    }

    struct Malformed: Error, Equatable {
        let what: String
        init(_ what: String) { self.what = what }
    }

    /// The largest head, and the longest line of a chunked body.
    static let longestHead = 65_536

    private enum Stage {
        case statusLine
        case headers(status: Int)
        case fixed(left: Int)
        case chunkSize
        case chunk(left: Int)
        case chunkEnd
        case trailers
        case untilClose
        case done
    }

    private var stage = Stage.statusLine
    private var fields: [String: String] = [:]
    private var headSize = 0
    private var buffer = Data()

    mutating func feed(_ data: Data) throws(Malformed) -> [Part] {
        buffer.append(data)
        var rest = buffer[...]
        var parts: [Part] = []
        while try step(&rest, &parts) {}
        buffer = Data(rest)
        return parts
    }

    /// The other side closed. Empty when that comes too early.
    mutating func close() throws(Malformed) -> [Part] {
        guard case .untilClose = stage else { return [] }
        stage = .done
        return [.end]
    }

    /// Takes one element from `rest`. `false` when more bytes are needed or nothing follows.
    private mutating func step(_ rest: inout Data, _ parts: inout [Part]) throws(Malformed) -> Bool {
        switch stage {
        case .statusLine:
            guard let line = try Self.line(&rest) else { return false }
            headSize = line.utf8.count
            fields = [:]
            let words = line.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
            guard words.count >= 2, words[0] == "HTTP/1.1" || words[0] == "HTTP/1.0", words[1].count == 3,
                let status = Self.number(words[1], radix: 10), (100...599).contains(status), status != 101
            else { throw Malformed("status line") }
            stage = .headers(status: status)
        case .headers(let status):
            guard let line = try Self.line(&rest) else { return false }
            headSize += line.utf8.count
            guard headSize <= Self.longestHead else { throw Malformed("headers too long") }
            if line.isEmpty {
                try beginBody(status, &parts)
            } else {
                try addField(line)
            }
        case .fixed(let left):
            guard left > 0 else { return end(&parts) }
            guard let data = Self.take(left, &rest) else { return false }
            parts.append(.body(data))
            stage = .fixed(left: left - data.count)
        case .chunkSize:
            guard let line = try Self.line(&rest) else { return false }
            let digits = line.prefix { $0 != ";" }.trimmingCharacters(in: .whitespaces)
            guard digits.count <= 8, let size = Self.number(digits, radix: 16) else { throw Malformed("chunk size") }
            headSize = 0
            stage = size == 0 ? .trailers : .chunk(left: size)
        case .chunk(let left):
            guard let data = Self.take(left, &rest) else { return false }
            parts.append(.body(data))
            stage = left == data.count ? .chunkEnd : .chunk(left: left - data.count)
        case .chunkEnd:
            guard let line = try Self.line(&rest) else { return false }
            guard line.isEmpty else { throw Malformed("chunk end") }
            stage = .chunkSize
        case .trailers:
            guard let line = try Self.line(&rest) else { return false }
            headSize += line.utf8.count
            guard headSize <= Self.longestHead else { throw Malformed("trailers too long") }
            if line.isEmpty { return end(&parts) }
        case .untilClose:
            guard let data = Self.take(.max, &rest) else { return false }
            parts.append(.body(data))
        case .done:
            rest = Data()
            return false
        }
        return true
    }

    private mutating func end(_ parts: inout [Part]) -> Bool {
        stage = .done
        parts.append(.end)
        return false
    }

    private mutating func addField(_ line: String) throws(Malformed) {
        guard let colon = line.firstIndex(of: ":"), colon != line.startIndex else { throw Malformed("header") }
        let name = line[..<colon].lowercased()
        guard !name.contains(where: \.isWhitespace) else { throw Malformed("header name") }
        let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        guard let earlier = fields[name] else {
            fields[name] = value
            return
        }
        guard name != "content-length", name != "transfer-encoding" else { throw Malformed("repeated \(name)") }
        fields[name] = earlier + ", " + value
    }

    private mutating func beginBody(_ status: Int, _ parts: inout [Part]) throws(Malformed) {
        // 100 to 199 announce the real answer.
        guard status >= 200 else {
            stage = .statusLine
            return
        }
        parts.append(.head(status: status, headers: fields))
        let length = fields["content-length"]
        if status == 204 || status == 304 {
            stage = .fixed(left: 0)
        } else if let encoding = fields["transfer-encoding"] {
            guard encoding.lowercased() == "chunked", length == nil else { throw Malformed("transfer encoding") }
            stage = .chunkSize
        } else if let length {
            guard let size = Self.number(length, radix: 10) else { throw Malformed("content length") }
            stage = .fixed(left: size)
        } else {
            stage = .untilClose
        }
    }

    /// The next line without its end, `nil` when it is not complete yet.
    private static func line(_ rest: inout Data) throws(Malformed) -> String? {
        guard let end = rest.firstIndex(of: 0x0A) else {
            guard rest.count <= longestHead else { throw Malformed("line too long") }
            return nil
        }
        var line = rest[rest.startIndex..<end]
        if line.last == 0x0D { line = line.dropLast() }
        rest = rest[(end + 1)...]
        guard line.count <= longestHead else { throw Malformed("line too long") }
        guard let text = String(bytes: line, encoding: .utf8) else { throw Malformed("text") }
        return text
    }

    private static func take(_ most: Int, _ rest: inout Data) -> Data? {
        guard !rest.isEmpty else { return nil }
        let data = Data(rest.prefix(most))
        rest = rest.dropFirst(data.count)
        return data
    }

    /// Digits only: `Int` alone also takes a sign.
    private static func number(_ text: some StringProtocol, radix: Int) -> Int? {
        guard !text.isEmpty, text.utf8.allSatisfy({ $0 != UInt8(ascii: "+") && $0 != UInt8(ascii: "-") }) else {
            return nil
        }
        return Int(text, radix: radix)
    }
}

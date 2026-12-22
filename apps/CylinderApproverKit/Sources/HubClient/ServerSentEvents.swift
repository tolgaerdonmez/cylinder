import Foundation

struct ServerSentEvent: Equatable {
    var id: String?
    var name = "message"
    var data = ""
}

/// Reads server-sent events from bytes cut anywhere.
struct ServerSentEventParser {
    struct TooLong: Error {}

    /// The events of the hub are thin, far below this.
    static let longestEvent = 65_536

    private var line: [UInt8] = []
    private var afterCarriageReturn = false
    private var size = 0
    private var id: String?
    private var name = ""
    private var data: [String] = []

    mutating func feed(_ chunk: Data) throws(TooLong) -> [ServerSentEvent] {
        var events: [ServerSentEvent] = []
        for byte in chunk {
            // A line ends with CR, LF or both.
            let endsPair = afterCarriageReturn && byte == 0x0A
            afterCarriageReturn = byte == 0x0D
            if endsPair { continue }
            if byte == 0x0D || byte == 0x0A {
                if let event = endLine() { events.append(event) }
            } else {
                size += 1
                guard size <= Self.longestEvent else { throw TooLong() }
                line.append(byte)
            }
        }
        return events
    }

    private mutating func endLine() -> ServerSentEvent? {
        defer { line = [] }
        guard !line.isEmpty else {
            defer { (size, id, name, data) = (0, nil, "", []) }
            guard !data.isEmpty else { return nil }
            return ServerSentEvent(
                id: id, name: name.isEmpty ? "message" : name, data: data.joined(separator: "\n"))
        }
        let text = String(decoding: line, as: UTF8.self)
        let parts = text.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        var value = parts.count == 2 ? parts[1] : ""
        if value.first == " " { value = value.dropFirst() }
        switch parts[0] {
        case "id": id = String(value)
        case "event": name = String(value)
        case "data": data.append(String(value))
        // A line that starts with ":" is a comment; "retry" is ours to decide.
        default:
            if data.isEmpty, id == nil, name.isEmpty { size = 0 }
        }
        return nil
    }
}

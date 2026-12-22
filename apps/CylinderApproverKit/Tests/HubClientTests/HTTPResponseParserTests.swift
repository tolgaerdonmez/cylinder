import Foundation
import Testing

@testable import HubClient

@Suite struct HTTPResponseParserTests {
    private struct Answer: Equatable {
        var status = 0
        var headers: [String: String] = [:]
        var body = ""
        var isComplete = false
    }

    private func read(_ text: String, cut: Int = .max, closes: Bool = true) throws -> Answer {
        var parser = HTTPResponseParser()
        var answer = Answer()
        var rest = Data(text.utf8)
        var parts: [HTTPResponseParser.Part] = []
        while !rest.isEmpty {
            parts += try parser.feed(rest.prefix(cut))
            rest = Data(rest.dropFirst(cut))
        }
        if closes { parts += try parser.close() }
        for part in parts {
            switch part {
            case .head(let status, let headers): (answer.status, answer.headers) = (status, headers)
            case .body(let data): answer.body += String(decoding: data, as: UTF8.self)
            case .end: answer.isComplete = true
            }
        }
        return answer
    }

    @Test(arguments: [1, 2, 7, Int.max]) func cutAnywhere(cut: Int) throws {
        let fixed = "HTTP/1.1 200 OK\r\nContent-Type: a/b\r\nX: 1\r\nx:2\r\ncontent-length: 5\r\n\r\nhellomore"
        #expect(
            try read(fixed, cut: cut, closes: false)
                == Answer(
                    status: 200, headers: ["content-type": "a/b", "x": "1, 2", "content-length": "5"], body: "hello",
                    isComplete: true))
        let chunked =
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 409 Conflict\r\nTransfer-Encoding: chunked\r\n\r\n"
            + "3;x=y\r\nabc\r\nA\r\n0123456789\r\n0\r\nTrailer: 1\r\n\r\n"
        let answer = try read(chunked, cut: cut, closes: false)
        #expect(answer.status == 409)
        #expect(answer.body == "abc0123456789")
        #expect(answer.isComplete)
    }

    @Test func bodyless() throws {
        #expect(try read("HTTP/1.1 204 No Content\r\n\r\n", closes: false).isComplete)
        #expect(try read("HTTP/1.1 200\r\nContent-Length: 0\r\n\r\n", closes: false).isComplete)
    }

    @Test func untilClose() throws {
        let text = "HTTP/1.0 200 OK\r\n\r\nabc"
        #expect(try !read(text, closes: false).isComplete)
        #expect(try read(text).isComplete)
        #expect(try read(text).body == "abc")
    }

    /// A part of an answer never counts as an answer.
    @Test(arguments: [
        "", "HTTP/1.1 200 OK\r\n", "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhell",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n",
    ])
    func cutShort(text: String) throws {
        #expect(try !read(text).isComplete)
    }

    @Test(arguments: [
        "SSH-2.0-x\r\n", "HTTP/2 200\r\n", "HTTP/1.1 +20 OK\r\n", "HTTP/1.1 99 x\r\n", "HTTP/1.1 101 Switch\r\n",
        "HTTP/1.1 200 OK\r\nno colon\r\n", "HTTP/1.1 200 OK\r\nA: 1\r\n folded: 2\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: +5\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n-1\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFF\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nab\r\n",
        "HTTP/1.1 200 OK\r\n\(String(repeating: "A: 1\r\n", count: 20_000))",
        String(repeating: "x", count: 70_000),
    ])
    func malformed(text: String) {
        #expect(throws: HTTPResponseParser.Malformed.self) { try read(text) }
    }
}

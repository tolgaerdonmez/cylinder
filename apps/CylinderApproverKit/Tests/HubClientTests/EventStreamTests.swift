import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

@Suite(.timeLimit(.minutes(1))) struct EventStreamTests {
    private static func change(_ seq: Int64, id: String = "ar_1") -> String {
        """
        id: \(seq)
        event: change
        data: {"seq":\(seq),"topic":"request","box":"devbox","id":"\(id)","state":"pending"}


        """
    }
    private static let ping = "event: ping\ndata: {\"time_ms\":1797175400000}\n\n"

    /// Follows until `count` updates arrived.
    private func updates(
        _ transport: ScriptedTransport, after seq: Int64?, count: Int, pace: StreamPace = .fast
    ) async -> [HubUpdate] {
        var got: [HubUpdate] = []
        for await update in makeClient(transport, pace: pace).updates(after: seq) {
            got.append(update)
            if got.count == count { break }
        }
        return got
    }

    private func seqs(_ updates: [HubUpdate]) -> [Int64] {
        updates.compactMap { if case .change(let change) = $0 { change.seq } else { nil } }
    }

    private func resumedFrom(_ transport: ScriptedTransport) -> [String?] {
        transport.requests.filter { $0.path == "/v1/events" }.map { $0.headers["Last-Event-ID"] }
    }

    @Test func resumesWithoutGapOrRepeat() async {
        let transport = ScriptedTransport(streams: [
            .answer(.events([Self.change(11), Self.ping, Self.change(12)], error: .connectionLost)),
            .failed(.timedOut),
            // This hub repeats what the client has.
            .answer(.events([Self.change(11) + Self.change(12) + Self.change(13), Self.change(13)])),
            .answer(.events([Self.change(14)], thenStaysOpen: true)),
        ])
        let got = await updates(transport, after: 10, count: 10)
        let pause = Duration.milliseconds(1)
        #expect(seqs(got) == [11, 12, 13, 14])
        #expect(got[3] == .disconnected(.transport(.connectionLost), retryIn: pause))
        #expect(got[4] == .disconnected(.transport(.timedOut), retryIn: pause))
        #expect(got.filter { $0 == .connected }.count == 3)
        #expect(!got.contains(.reset))
        #expect(resumedFrom(transport) == ["10", "12", "12", "13"])
        // Each connection is a call of its own.
        #expect(Set(transport.requests.compactMap { $0.headers["Cy-Nonce"] }).count == 4)
    }

    @Test func aStreamCutAnywhereReadsTheSame() async {
        let bytes = Self.change(11) + Self.ping + Self.change(12)
        let transport = ScriptedTransport(streams: [
            .answer(.events(bytes.map(String.init), thenStaysOpen: true))
        ])
        #expect(seqs(await updates(transport, after: 10, count: 3)) == [11, 12])
    }

    @Test func resetStartsAgainFromTheHubsNumber() async {
        let transport = ScriptedTransport(streams: [
            // A new database: the numbers are lower than ours.
            .answer(.events(["id: 3\nevent: reset\ndata: {\"seq\":3}\n\n" + Self.change(4)]))
        ])
        let got = await updates(transport, after: 900, count: 5)
        #expect(got.prefix(2) == [.connected, .reset])
        #expect(seqs(got) == [4])
        #expect(resumedFrom(transport) == ["900", "4"])
    }

    @Test func resetWithoutANumber() async {
        let transport = ScriptedTransport(streams: [.answer(.events(["event: reset\ndata: {}\n\n"]))])
        let got = await updates(transport, after: 900, count: 5)
        #expect(got[1] == .reset)
        // Nothing to resume from, so the reconnect asks for a reload again.
        #expect(got[3...] == [.connected, .reset])
        #expect(resumedFrom(transport) == ["900", nil])
    }

    /// Without a first number, what happened between two connections is unknown.
    @Test func aGapThatCannotBeResumedIsAReset() async {
        let transport = ScriptedTransport(streams: [.answer(.events([Self.ping]))])
        let got = await updates(transport, after: nil, count: 4)
        #expect(got[0] == .connected)
        #expect(got[2...] == [.connected, .reset])
    }

    @Test func aChangeThatCannotBeReadIsAReset() async {
        let transport = ScriptedTransport(streams: [
            .answer(.events(["id: 11\nevent: change\ndata: {\"seq\":\"x\"}\n\n", "event: later\ndata: 1\n\n"]))
        ])
        let got = await updates(transport, after: 10, count: 4)
        #expect(got.prefix(2) == [.connected, .reset])
        #expect(resumedFrom(transport) == ["10", "11"])
    }

    @Test func silenceEndsAConnection() async {
        let pace = StreamPace(silence: .milliseconds(80), pause: { _ in .milliseconds(1) })
        let transport = ScriptedTransport(streams: [.answer(.events([Self.change(11)], thenStaysOpen: true))])
        let got = await updates(transport, after: 10, count: 4, pace: pace)
        #expect(got[2] == .disconnected(.transport(.timedOut), retryIn: .milliseconds(1)))
        #expect(got[3] == .connected)
    }

    @Test(arguments: [("device_revoked", 403), ("unsupported_version", 400), ("clock_skew", 401)])
    func someErrorsEndIt(code: String, status: Int) async {
        let body = #"{ "error": { "code": "\#(code)", "message": "" } }"#
        let transport = ScriptedTransport(
            streams: [.answer(.events([body], status: status, type: "application/json"))]
        ) { _ in ok(Example.info) }
        var got: [HubUpdate] = []
        for await update in makeClient(transport).updates(after: 1) { got.append(update) }
        guard got.count == 1, case .disconnected(.refused(let refusal), nil) = got[0] else {
            Issue.record("\(got)")
            return
        }
        #expect(refusal.code.rawValue == code)
        #expect(refusal.hubTime == (code == "clock_skew" ? 1_797_175_999_000 : nil))
        #expect(resumedFrom(transport).count == 1)
    }

    @Test func otherAnswersAreTriedAgain() async {
        let limited = #"{ "error": { "code": "rate_limited", "message": "", "retry_after_ms": 99999999 } }"#
        let transport = ScriptedTransport(streams: [
            .answer(.events([], status: 502, type: "text/html")),
            .answer(.events([limited], status: 429, type: "application/json")),
            .answer(.events(["<html>"], type: "text/html")),
            .answer(.events([String(repeating: "x", count: 70_000)])),
        ])
        let got = await updates(transport, after: 1, count: 6)
        #expect(got[0] == .disconnected(.hubNotRunning, retryIn: .milliseconds(1)))
        // The hub's wish counts, up to a limit.
        guard case .disconnected(.refused, .milliseconds(5)) = got[1] else {
            Issue.record("\(got[1])")
            return
        }
        #expect(got[2] == .disconnected(.unreadable("the events are not an event stream"), retryIn: .milliseconds(1)))
        #expect(got[3] == .connected)
        #expect(got[4] == .disconnected(.unreadable("an event is too long"), retryIn: .milliseconds(1)))
        #expect(got[5] == .connected)
    }

    @Test func aKeyThatCannotSignIsTriedAgain() async {
        var got: [HubUpdate] = []
        for await update in makeClient(ScriptedTransport(), key: BrokenKey()).updates(after: 1) {
            got.append(update)
            if got.count == 2 { break }
        }
        for update in got {
            guard case .disconnected(.transport(.other), .some) = update else {
                Issue.record("\(update)")
                return
            }
        }
    }

    /// The pause grows until a connection holds. The ping every stream opens with is not enough.
    @Test func thePauseGrows() async {
        let pace = StreamPace(pause: { .microseconds($0 + 1) })
        let transport = ScriptedTransport(streams: [
            .failed(.timedOut), .answer(.events([])), .answer(.events([Self.ping])),
            .answer(.events([Self.ping, Self.ping])), .answer(.events([Self.change(2)])),
        ])
        let pauses = await updates(transport, after: 1, count: 10, pace: pace).compactMap { update in
            if case .disconnected(_, let pause) = update { pause } else { nil }
        }
        #expect(pauses == [1, 2, 3, 1, 1].map { .microseconds($0) })
        #expect((0...7).map(StreamPace().pause) == [1, 2, 4, 8, 16, 30, 30, 30].map { .seconds($0) })
    }

    @Test func stoppingClosesTheConnection() async {
        let (closed, signal) = AsyncStream<Void>.makeStream()
        let (body, output) = AsyncThrowingStream<Data, any Error>.makeStream()
        output.onTermination = { _ in signal.finish() }
        output.yield(Data(Self.change(11).utf8))
        let transport = ScriptedTransport(streams: [
            .answer(TransportStream(status: 200, headers: ["content-type": "text/event-stream"], body: body))
        ])
        _ = await updates(transport, after: 10, count: 2)
        for await _ in closed {}
        #expect(transport.requests.count == 1)
    }

    @Test func parser() throws {
        var parser = ServerSentEventParser()
        let events = try parser.feed(Data(": hello\r\nretry: 5\r\n\r\nid:7\rdata: a\rdata:  b\r\revent: x\n\ndata\n\n".utf8))
        #expect(events == [ServerSentEvent(id: "7", data: "a\n b"), ServerSentEvent(data: "")])
        // An event that is not complete is not an event.
        #expect(try parser.feed(Data("data: {}\n".utf8)).isEmpty)
        // Comments alone may go on for ever.
        parser = ServerSentEventParser()
        for _ in 0..<2000 { _ = try parser.feed(Data((":" + String(repeating: "k", count: 60) + "\n").utf8)) }
    }
}

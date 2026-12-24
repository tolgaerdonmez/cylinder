import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import FakeHub

/// The loopback server and the command, over real connections to 127.0.0.1.
@Suite struct ServerTests {
    /// Runs `body` with the base address of a served hub, then stops the server.
    private func serving(
        _ hub: any FakeHubControlling, _ body: @Sendable (String) async throws -> Void
    ) async throws {
        let (ports, ready) = AsyncStream<UInt16>.makeStream()
        let server = Task { try await FakeHubs.serve(hub, port: 0) { ready.yield($0) } }
        defer { server.cancel() }
        var iterator = ports.makeAsyncIterator()
        let port = try #require(await iterator.next())
        try await body("http://127.0.0.1:\(port)")
        server.cancel()
        try await server.value
    }

    private func url(_ base: String, _ call: TransportRequest) -> URLRequest {
        var request = URLRequest(url: URL(string: base + call.path)!)
        request.httpMethod = call.method
        for (name, value) in call.headers { request.setValue(value, forHTTPHeaderField: name) }
        if !call.body.isEmpty { request.httpBody = call.body }
        return request
    }

    @Test func callsAndEventsOverHTTP() async throws {
        let (hub, phone) = try await Phone.paired(.twoPending)
        try await serving(hub) { base in
            let session = URLSession(configuration: .ephemeral)
            let info = TransportRequest(method: "GET", path: "/v1/info")
            let (data, _) = try await session.data(for: url(base, info))
            #expect(try ContractJSON.decoder().decode(HubInfo.self, from: data).protocols == ["cylinder-hub/1"])

            let (bytes, response) = try await session.bytes(for: url(base, phone.call("GET", "/v1/events")))
            #expect((response as? HTTPURLResponse)?.statusCode == 200)

            let request = try #require(try await phone.pending().first)
            let decision = try await SignedObject.sign(
                ContractJSON.encoder().encode(phone.decision(on: request)), as: .decision, with: phone.decide)
            let post = try await phone.call(
                "POST", "/v1/requests/\(request.id)/decision", body: ContractJSON.encoder().encode(decision))
            let (answer, _) = try await session.data(for: url(base, post))
            #expect(try ContractJSON.decoder().decode(HubRequest.self, from: answer).state == .approved)

            var lines: [String] = []
            for try await line in bytes.lines {
                lines.append(line)
                if lines.count == 5 { break }
            }
            #expect(lines[0] == "event: ping" && lines[3] == "event: change")
            #expect(lines[4].contains(request.id))

            // The answer gets lost: the connection breaks.
            // More than once, because URLSession repeats a GET by itself.
            await hub.failNextCalls(20, with: .connectionLost, afterHandling: true)
            await #expect(throws: URLError.self) { try await session.data(for: url(base, info)) }
            await hub.failNextCalls(0, with: .connectionLost, afterHandling: true)
            // Too large a body.
            let big = TransportRequest(
                method: "POST", path: "/v1/commands", body: Data(repeating: 0x20, count: 65_537))
            let refused = try? await session.data(for: url(base, big)).1 as? HTTPURLResponse
            #expect(refused == nil || refused?.statusCode == 400)
        }
    }

    @Test func malformedHeads() {
        #expect(LoopbackServer.parse(Data("GET /v1/info HTTP/1.1\r\nCy-Time:  5 ".utf8))?.headers == ["cy-time": "5"])
        for head in ["", "GET", "GET /v1/info", "GET http://x/ HTTP/1.1", "GET /a b HTTP/1.1", "GET / HTTP/1.1\r\nx"] {
            #expect(LoopbackServer.parse(Data(head.utf8)) == nil, "\(head)")
        }
        #expect(LoopbackServer.parse(Data([0xFF, 0xFE])) == nil)
    }

    @Test func options() throws {
        #expect(try FakeHubCommand.parse([]) == .init())
        #expect(try FakeHubCommand.parse(["--help"]) == nil)
        #expect(
            try FakeHubCommand.parse(["--scene", "busy-day", "--port", "0", "--hub", "https://a", "--tiers", "word", "--yes"])
                == .init(scene: .busyDay, port: 0, hub: "https://a", tiers: [.word], confirms: true))
        #expect(try FakeHubCommand.parse(["--hold-ms", "0"])?.holdMs == 0)
        for bad in [["--hold-ms", "500"], ["--hold-ms", "x"], ["--scene"], ["--scene", "x"], ["--port", "70000"], ["--tiers", "auto"], ["--tiers", ""], ["x"]] {
            #expect(throws: FakeHubCommand.BadArgument.self) { try FakeHubCommand.parse(bad) }
        }
    }

    @Test func everySceneAndRequestByName() async throws {
        let hub = FakeHub(scene: .quiet, now: Phone.start)
        let session = FakeHubCommand.Session(hub: hub, options: .init()) { _ in }
        for scene in FakeScene.allCases {
            #expect(await session.obey(scene.rawValue))
            #expect(await hub.scene == scene)
        }
        #expect(await session.obey("quiet"))
        for sample in SampleRequest.allCases { #expect(await session.obey("request \(sample.rawValue)")) }
        #expect(await hub.requests.count { $0.row.state == .pending } == SampleRequest.allCases.count)
        let answered = try #require(await hub.requests.first { $0.row.state == .pending && $0.row.tier == .word }).row.id
        #expect(await session.obey("orchestrator \(answered)"))
        #expect(await hub.requests.first { $0.row.id == answered }?.row.resolution?.decidedBy == .orchestrator)
        #expect(await session.obey("orchestrator"))
        #expect(await session.obey("nonsense"))
        #expect(await !session.obey("quit"))
    }

    @Test func pairingAtTheTerminal() async throws {
        for (answer, state) in [("yes", PairingState.confirmed), ("no", .rejected)] {
            let hub = FakeHub(scene: .quiet, now: Phone.start)
            let session = FakeHubCommand.Session(hub: hub, options: .init()) { _ in }
            let phone = Phone(transport: hub.transport, now: Phone.start)
            let offer = await hub.openPairing(hub: "x")
            _ = try await phone.claim(offer)
            await session.show(.init(text: "", claimed: offer.id))
            #expect(await session.obey(answer))
            #expect(try await phone.get("/v1/pair/\(offer.id)", as: PairingStatus.self).state == state)
            _ = await session.obey("remove")
            #expect(await hub.devices.count(where: \.onRoster) == 1)
        }
    }
}

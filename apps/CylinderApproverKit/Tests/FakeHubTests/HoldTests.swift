import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import FakeHub

/// A box that holds an answer until it counts, and what can be done about it until then (contract 1.14).
@Suite struct HoldTests {
    private func hub(_ scene: FakeScene = .quiet) async throws -> (any FakeHubControlling, Phone) {
        try await Phone.paired(scene, holdMs: 6000)
    }

    private func ask(
        _ hub: any FakeHubControlling, _ sample: SampleRequest = .readPulls, holdMs: Int64? = 6000,
        expiresIn: Duration = .seconds(3600)
    ) async throws -> HubRequest {
        try await hub.addRequest(sample.request(now: Phone.start, expiresIn: expiresIn, holdMs: holdMs))
    }

    private func look(_ phone: Phone, _ request: HubRequest, after time: Duration = .zero) async throws -> HubRequest {
        try await phone.get("/v1/requests/\(request.id)", at: phone.now + time)
    }

    private func send(
        _ phone: Phone, _ command: String, _ request: HubRequest, _ decision: SignedObject?, holdMs: Int64? = nil,
        with key: SoftKey? = nil, after time: Duration = .zero
    ) async throws -> TransportResponse {
        let body = CommandBody(
            command: command, box: request.box, request: request.id,
            decision: DecisionRef.digest(ofBody: try #require(decision?.body)), holdMs: holdMs, device: phone.id,
            issuedAt: phone.now, expiresAt: phone.now + .seconds(86_400))
        let signed = try await SignedObject.sign(
            ContractJSON.encoder().encode(body), as: .command, with: key ?? phone.auth)
        return try await phone.post("/v1/commands", signed, at: phone.now + time)
    }

    private func undo(
        _ phone: Phone, _ request: HubRequest, _ decision: SignedObject?, after time: Duration = .zero
    ) async throws -> TransportResponse { try await send(phone, "decision.undo", request, decision, after: time) }

    @Test func anAnswerCountsWhenItsTimeIsOver() async throws {
        for (verdict, end) in [("approve", RequestState.approved), ("deny", .denied)] {
            let (hub, phone) = try await hub()
            let request = try await ask(hub), before = try await phone.get("/v1/grants", as: GrantPage.self).grants.count
            let held = try await phone.decide(request, verdict).decoded(HubRequest.self)
            #expect(held.state == .submitted && held.resolution?.confirmedByBox == false)
            #expect((5000...6000).contains(try #require(held.resolution?.held).leftMs))
            #expect(try await phone.get("/v1/grants", as: GrantPage.self).grants.count == before, "nothing is given yet")
            await hub.advance(by: .seconds(5))
            #expect(try await look(phone, request).state == .submitted)
            await hub.advance(by: .seconds(1))
            let final = try await look(phone, request)
            #expect(final.state == end && final.resolution?.held == nil && final.resolution?.confirmedByBox == true)
            let after = try await phone.get("/v1/grants", as: GrantPage.self, at: phone.now + .seconds(6)).grants.count
            #expect(after == (end == .approved ? before + 1 : before))
            #expect(try await undo(phone, request, final.resolution?.signed).refusal == "409 not_held")
        }
    }

    @Test func takenBackItWaitsAgain() async throws {
        for verdict in ["approve", "deny"] {
            let (hub, phone) = try await hub()
            let request = try await ask(hub)
            let held = try await phone.decide(request, verdict).decoded(HubRequest.self)
            let answer = try await undo(phone, request, held.resolution?.signed).decoded(CommandStatus.self)
            #expect(answer.state == .applied)
            await hub.advance(by: .seconds(10))
            let again = try await look(phone, request)
            #expect(again.state == .pending && again.resolution == nil && again.signed == request.signed)
            // It never counts again, and a new answer does.
            let first = try #require(await hub.receivedDecisions.first)
            #expect(try await phone.post("/v1/requests/\(request.id)/decision", first).decoded(HubRequest.self).state == .pending)
            let new = try await phone.send(phone.decision(on: request) { $0.decidedAt = phone.now + .seconds(1) })
            #expect(try new.decoded(HubRequest.self).state == .submitted)
            let feed = try await phone.get("/v1/activity?level=routine", as: ActivityPage.self).items
            let actions = feed.compactMap { if case .event(let event) = $0 { event.action } else { nil } }
            #expect(actions.contains("approval.held") && actions.contains("approval.undone"))
        }
    }

    @Test func tooLateOnRequest() async throws {
        let (_, phone) = try await hub(.undoTooLate)
        let request = try #require(try await phone.pending().first)
        let held = try await phone.decide(request).decoded(HubRequest.self)
        #expect(held.state == .submitted)
        #expect(try await undo(phone, request, held.resolution?.signed).decoded(CommandStatus.self).state == .expired)
        #expect(try await look(phone, request).state == .approved)
    }

    /// The box that was away gets the answer and its take-back one after the other.
    @Test func aBoxThatWasAway() async throws {
        let (hub, phone) = try await hub()
        let request = try await ask(hub, .clusterAdmin)
        let sent = try await phone.decide(request).decoded(HubRequest.self)
        #expect(sent.box == "harbor" && sent.state == .submitted && sent.resolution?.held == nil)
        let command = try await undo(phone, request, sent.resolution?.signed).decoded(CommandStatus.self)
        #expect(command.state == .queued)
        #expect(try await look(phone, request).state == .submitted, "nobody says it was taken back before the box did")
        await hub.advance(by: .seconds(21))
        #expect(try await phone.get("/v1/commands/\(command.id)", as: CommandStatus.self).state == .applied)
        #expect(try await look(phone, request).state == .pending)
    }

    @Test func aNoteFollowsADenial() async throws {
        let (hub, phone) = try await hub()
        let request = try await ask(hub, expiresIn: .seconds(10))
        let first = try await phone.decide(request, "deny").decoded(HubRequest.self)
        let longer = try await send(phone, "decision.hold", request, first.resolution?.signed, holdMs: 120_000)
        #expect(try longer.decoded(CommandStatus.self).state == .applied)
        #expect(try await look(phone, request).resolution?.held.map { $0.leftMs > 110_000 } == true)
        // Longer than the request would have waited.
        await hub.advance(by: .seconds(30))
        func second(_ change: (inout DecisionBody) -> Void) async throws -> TransportResponse {
            try await phone.send(
                phone.decision(on: request) {
                    ($0.decision, $0.decidedAt, $0.note) = ("deny", phone.now + .seconds(30), "ask for less")
                    change(&$0)
                })
        }
        #expect(try await second { $0.decision = "approve" }.refusal == "409 already_decided")
        #expect(try await second { $0.decidedAt = phone.now }.refusal == "409 already_decided")
        let noted = try await second { _ in }.decoded(HubRequest.self)
        #expect(noted.resolution?.note == "ask for less" && noted.resolution?.held.map { $0.leftMs <= 6000 } == true)
        #expect(try await undo(phone, request, first.resolution?.signed).refusal == "409 not_held")
        await hub.advance(by: .seconds(6))
        let final = try await look(phone, request)
        #expect(final.state == .denied && final.resolution?.note == "ask for less")
        #expect(try await second { $0.decidedAt = phone.now + .seconds(60) }.refusal == "409 already_decided")
    }

    @Test func whatIsRefused() async throws {
        let (hub, phone) = try await hub()
        let request = try await ask(hub, .clusterAdmin)
        let approval = try await phone.decide(request).decoded(HubRequest.self).resolution?.signed
        #expect(try await send(phone, "decision.hold", request, approval, holdMs: 2000).refusal == "400 invalid")
        #expect(try await undo(phone, request, request.signed).refusal == "409 not_held")
        let word = Phone(transport: hub.transport, name: "word", now: Phone.start)
        try await word.pair(with: hub, tiers: [.word])
        #expect(try await undo(word, request, approval).refusal == "403 tier_not_allowed")

        // A box that does not hold, and a hub that does not know how.
        let atOnce = try await ask(hub, holdMs: nil)
        let done = try await phone.decide(atOnce).decoded(HubRequest.self)
        #expect(done.state == .approved && done.resolution?.held == nil)
        #expect(try await undo(phone, atOnce, done.resolution?.signed).refusal == "400 invalid")
        #expect(try await phone.get("/v1/info", as: HubInfo.self).features.undo)
        await hub.enter(.jobAsksOldHub)
        #expect(try await !phone.get("/v1/info", as: HubInfo.self).features.undo)
        let old = try await ask(hub)
        let held = try await phone.decide(old, "deny").decoded(HubRequest.self)
        #expect(held.state == .submitted && held.resolution?.held == nil)
        #expect(try await undo(phone, old, held.resolution?.signed).refusal == "400 unsupported_version")
        await hub.advance(by: .seconds(6))
        #expect(try await look(phone, old).state == .denied)
    }
}

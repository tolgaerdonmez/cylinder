import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing

@testable import ApproverCore

/// An answer that does not count yet: held at its box, taken back, and a denial with its note.
extension CoreTests.DecisionFlowTests {
    private func isHeld(_ flow: DecisionFlow) -> Bool { if case .held = flow.phase { true } else { false } }
    private func isFinal(_ flow: DecisionFlow) -> Bool { if case .decidedHere = flow.phase { true } else { false } }
    private func left(_ flow: DecisionFlow) -> Double { flow.undoEnds.map { ($0 - .now) / .seconds(1) } ?? 0 }
    private func times(_ rig: Rig) async -> [Int] { await rig.decisions.compactMap { $0.fields["decided_at"] as? Int } }

    private func answer(_ verdict: DecisionVerdict, _ flow: DecisionFlow, note: String? = nil) async throws {
        if verdict == .approve { return try await flow.tickAndApprove() }
        await flow.deny(try #require(flow.request), note: note)
    }

    @Test(arguments: [DecisionVerdict.approve, .deny])
    func anAnswerIsHeldAndThenCounts(_ verdict: DecisionVerdict) async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.parserFix, holdMs: 6000))
        #expect(flow.request?.undoTime == .seconds(6))
        try await answer(verdict, flow)
        #expect(isHeld(flow) && left(flow) > 1 && left(flow) <= 6, "\(flow.phase) \(left(flow))")
        #expect(await rig.decisions.count == 1)
        await until("it waits for him no more") { rig.session.pending.requests.isEmpty }
        await rig.advance(by: .seconds(7))
        await until("it counts") { isFinal(flow) }
        #expect(flow.undoEnds == nil && flow.takingBack == nil)
        // Too late for everything.
        await flow.takeBack()
        #expect(await flow.denyAgain(note: "x") == .tooLate)
        #expect(await rig.decisions.count == 1 && rig.wire.calls.allSatisfy { !$0.hasSuffix("/commands") })
    }

    /// The app is gone right after the answer, and it counts all the same.
    @Test(arguments: [DecisionVerdict.approve, .deny])
    func anAnswerNeedsNoAppAnyMore(_ verdict: DecisionVerdict) async throws {
        let rig = try await Rig.live(.quiet)
        let request = rig.request(.readPulls, holdMs: 6000)
        let flow = try await rig.open(request)
        try await answer(verdict, flow)
        rig.session.setForeground(false)
        rig.wire.cut(.timedOut)
        rig.wire.forget()
        await rig.advance(by: .seconds(7))
        rig.wire.cut(nil)
        rig.session = rig.newSession()
        await rig.session.start()
        await rig.goLive()
        let again = try #require(rig.session.decision(for: request.id) as? DecisionFlow)
        await until("the hub has it") { isFinal(again) }
        #expect(await rig.decisions.count == 1)
    }

    @Test(arguments: [DecisionVerdict.approve, .deny])
    func takenBackItCanBeAnsweredAnew(_ verdict: DecisionVerdict) async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.parserFix, holdMs: 6000))
        flow.tickAll()
        let ticks = flow.confirmed
        try await answer(verdict, flow)
        await flow.takeBack()
        await until("it waits again") { flow.phase == .open }
        #expect(flow.takingBack == nil && flow.undoEnds == nil && flow.notice == nil)
        #expect(flow.confirmed == ticks, "as it was before the answer")
        #expect(rig.prompts.reasons.count == (verdict == .approve ? 1 : 0), "taking back asks for nothing")
        await until("it is in the list again") { rig.session.pending.requests.count == 1 }
        await rig.advance(by: .seconds(7))
        await until("the first second is over") { flow.readiness == .ready }
        #expect(flow.phase == .open, "the first answer never counts")

        try await answer(verdict, flow)
        #expect(isHeld(flow))
        let times = await times(rig)
        #expect(times.count == 2 && times[0] < times[1])
        #expect(rig.prompts.reasons.count == (verdict == .approve ? 2 : 0), "a new yes is a new Face ID")
        await rig.advance(by: .seconds(7))
        await until("the second one counts") { isFinal(flow) }
    }

    /// Two answers in the same millisecond, or a clock that was set back.
    @Test func aNewAnswerIsAlwaysTheLaterOne() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        for _ in 0..<2 {
            await flow.deny(try #require(flow.request), note: nil)
            await flow.takeBack()
            await until("it waits again") { flow.phase == .open }
            rig.clock.advance(by: .seconds(-2))
        }
        await flow.deny(try #require(flow.request), note: nil)
        #expect(await flow.denyAgain(note: "ask for less") == .taken)
        let times = await times(rig)
        #expect(times.count == 4 && times == times.sorted() && Set(times).count == 4, "\(times)")
    }

    @Test func undoTooLate() async throws {
        let rig = try await Rig.live(.undoTooLate)
        let flow = try await rig.open(try rig.id(titled: "github-worker on acme/lib"))
        try await flow.tickAndApprove()
        #expect(isHeld(flow))
        await flow.takeBack()
        await until("the box says so") { isFinal(flow) }
        #expect(flow.takingBack == .tooLate)
    }

    /// The box is away: his answer and its take-back lie beside each other at the hub.
    @Test func undoBeforeTheBoxHasIt() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.clusterAdmin, holdMs: 6000))
        try await flow.tickAndApprove()
        guard case .waitingForBox = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(left(flow) > 1)
        await flow.takeBack()
        guard case .waitingForBox = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(flow.takingBack == .waitingForBox, "nobody knows yet")
        await rig.advance(by: .seconds(21))
        await until("the box took it back") { flow.phase == .open }
        await rig.advance(by: .seconds(30))
        #expect(flow.phase == .open && flow.takingBack == nil)
    }

    @Test func undoThatWasLostOnTheWay() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        try await flow.tickAndApprove()
        let sent = Bodies()
        // The first one is lost, as on a connection that slept.
        rig.wire.handle { (call, _) async throws(TransportError) in
            guard call.path.hasSuffix("/commands") else { return nil }
            sent.add(call.body)
            if sent.all.count == 1 { throw .connectionLost }
            return nil
        }
        await flow.takeBack()
        await until("it waits again") { flow.phase == .open }
        #expect(sent.all.count == 2 && sent.all[0] == sent.all[1], "the same command again")
    }

    @Test func undoThatCouldNotBeSent() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        try await flow.tickAndApprove()
        rig.wire.handle { (call, _) async throws(TransportError) in
            if call.path.hasSuffix("/commands") { throw .timedOut }
            return nil
        }
        await flow.takeBack()
        #expect(flow.takingBack == .failed && isHeld(flow), "the answer stands, and nothing else is claimed")
        await rig.advance(by: .seconds(7))
        await until("it counts") { isFinal(flow) }
    }

    /// "Undo" is quicker than the answer: that still goes first, or the hub would know nothing to take back.
    @Test func undoWhileTheAnswerIsOnItsWay() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        let request = try #require(flow.request)
        let gate = AsyncStream.makeStream(of: Void.self)
        rig.wire.forget()
        rig.wire.handle { (call, _) async throws(TransportError) in
            if call.path.hasSuffix("/decision") { for await _ in gate.stream { break } }
            return nil
        }
        async let denying: Void = flow.deny(request, note: nil)
        await until("it is on its way") { rig.wire.calls.contains { $0.hasSuffix("/decision") } }
        async let undoing: Void = flow.takeBack()
        try await Task.sleep(for: .milliseconds(40))
        #expect(!rig.wire.calls.contains { $0.hasSuffix("/commands") } && flow.takingBack == .sending)
        gate.continuation.yield()
        _ = await (denying, undoing)
        await until("it waits again") { flow.phase == .open }
        let posts = rig.wire.calls.filter { $0.hasPrefix("POST") }
        #expect(posts.count == 2 && posts[0].hasSuffix("/decision") && posts[1].hasSuffix("/commands"), "\(posts)")
    }

    /// The answer never came to the hub, so there is nothing to take back: the request still waits.
    @Test func undoOfAnAnswerThatNeverArrived() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        rig.wire.handle { (call, _) async throws(TransportError) in
            if call.path.hasSuffix("/decision") { throw .timedOut }
            return nil
        }
        try await flow.tickAndApprove()
        guard case .notDelivered = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        await flow.takeBack()
        await until("it waits again") { flow.phase == .open }
        #expect(flow.takingBack == nil)
        #expect(await rig.decisions.isEmpty)
    }

    /// The hub was started anew, or another device was faster.
    @Test func theHubKnowsNoSuchAnswer() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        try await flow.tickAndApprove()
        rig.wire.handle { (call, _) async throws(TransportError) in
            call.path.hasSuffix("/commands") ? .refusal(409, .notHeld) : nil
        }
        await flow.takeBack()
        // What the hub says of the request counts, and never "taken back" on a guess.
        await until("it says where it stands") { isHeld(flow) || isFinal(flow) }
        #expect(flow.phase != .open)
    }

    /// The Mac's app is always connected and tells of what is new. What he took back himself is not.
    @Test func whatHeTookBackIsNoNews() async throws {
        let rig = try await Rig.live(.quiet, platform: .macos)
        let request = rig.request(.readPulls, holdMs: 6000)
        let flow = try await rig.open(request)
        await until("it was told") { rig.notifier.posts.map(\.id) == [request.id] }
        await flow.deny(try #require(flow.request), note: nil)
        await until("it is gone") { rig.notifier.shown.isEmpty && rig.session.pending.requests.isEmpty }
        await flow.takeBack()
        await until("it waits again") { rig.session.pending.requests.count == 1 && flow.phase == .open }
        // Another one that is news, so that everything before it was delivered.
        let other = rig.request(.docsTypo)
        _ = try await rig.hub.addRequest(other)
        await until("the other one is told") { rig.notifier.posts.contains { $0.id == other.id } }
        #expect(rig.notifier.posts.map(\.id) == [request.id, other.id])
    }

    /// On iOS, taking an answer back and refreshing in the background still does not re-notify the same request.
    @Test(arguments: [DecisionVerdict.approve, .deny])
    func whatHeTookBackIsNoNewsInBackground(_ verdict: DecisionVerdict) async throws {
        let rig = try await Rig.live(.quiet)
        let request = rig.request(.readPulls, holdMs: 6000)
        let flow = try await rig.open(request)
        await until("it was told") { rig.notifier.posts.map(\.id) == [request.id] }
        try await answer(verdict, flow)
        await until("it is gone") { rig.notifier.shown.isEmpty && rig.session.pending.requests.isEmpty }
        await flow.takeBack()
        rig.session.setForeground(false)
        #expect(await rig.session.refreshInBackground())
        await until("it waits again") { rig.session.pending.requests.count == 1 }
        let other = rig.request(.docsTypo)
        _ = try await rig.hub.addRequest(other)
        #expect(await rig.session.refreshInBackground())
        #expect(rig.notifier.posts.map(\.id) == [request.id, other.id])
    }

    // MARK: A note after a denial

    @Test func aNoteHoldsAndDeniesAgain() async throws {
        let rig = try await Rig.live(.quiet)
        let request = rig.request(.parserFix, holdMs: 6000)
        let flow = try await rig.open(request)
        await flow.deny(try #require(flow.request), note: nil)
        await flow.hold(for: .seconds(120))
        #expect(left(flow) > 100 && left(flow) <= 120)
        await rig.advance(by: .seconds(20))
        await flow.reload()
        #expect(isHeld(flow), "it waits for his note")
        #expect(await flow.denyAgain(note: "ask for less") == .taken)
        #expect(isHeld(flow) && left(flow) > 1 && left(flow) <= 6, "its time starts anew: \(left(flow))")
        let sent = await rig.decisions
        #expect(sent.count == 2 && sent[0].fields["note"] == nil && sent[1].fields["note"] as? String == "ask for less")
        #expect(sent.allSatisfy { $0.fields["decision"] as? String == "deny" } && rig.prompts.reasons.isEmpty)
        await rig.advance(by: .seconds(7))
        await until("it counts") { isFinal(flow) }
        let row = try await rig.session.link.call { try await $0.request(request.id) }
        #expect(row.resolution?.note == "ask for less")
    }

    @Test func aNoteThatCameTooLate() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.parserFix, holdMs: 6000))
        await flow.deny(try #require(flow.request), note: nil)
        // The app does not hear that it counts by now.
        rig.wire.handle { (call, _) async throws(TransportError) in
            if call.method == "GET", call.path.hasPrefix("/v1/requests/") { throw .timedOut }
            return nil
        }
        await rig.advance(by: .seconds(7))
        #expect(await flow.denyAgain(note: "ask for less") == .tooLate)
        #expect(isFinal(flow))
    }

    /// The box was away for longer than the hub waits: the hub took the note, and the first denial had counted. It then
    /// says that this device denied, without a note and without a signature.
    @Test(arguments: [200, 409])
    func aNoteThatTheHubFoundTooLate(status: Int) async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.parserFix, holdMs: 6000))
        await flow.deny(try #require(flow.request), note: nil)
        let isRefused = Mutex(false)
        rig.wire.handle { (call, hub) async throws(TransportError) in
            let isNote = call.method == "POST" && call.path.hasSuffix("/decision")
            guard isNote || call.path.hasPrefix("/v1/requests/") else { return nil }
            // As the hub writes it: what the box said, and neither the note nor a signature.
            func firstOne(_ row: [String: Any]) -> [String: Any] {
                var row = row, resolution = row["resolution"] as? [String: Any] ?? [:]
                resolution["signed"] = NSNull()
                resolution["note"] = nil
                resolution["held"] = nil
                (row["resolution"], row["state"]) = (resolution, "denied")
                return row
            }
            if isNote, status == 409 {
                isRefused.withLock { $0 = true }
                rig.clock.advance(by: .seconds(7))
                return .refusal(409, .alreadyDecided)
            }
            let answer = try await hub.send(call)
            guard let row = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any],
                isRefused.withLock({ $0 }) || row["state"] as? String == "denied",
                let data = try? JSONSerialization.data(withJSONObject: firstOne(row))
            else { return answer }
            return TransportResponse(status: 200, headers: answer.headers, body: data)
        }
        #expect(await flow.denyAgain(note: "ask for less") == (status == 409 ? .tooLate : .taken))
        await rig.advance(by: .seconds(7))
        await until("it counts") { isFinal(flow) }
        guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(receipt.decision == .deny && (receipt.noteIsLost || status == 409), "nobody else denied it")
        // The same again, now that nothing is under way any more.
        await flow.reload()
        #expect(flow.phase == .decidedHere(receipt))
    }

    /// Only a denial is taken from the hub's word, and only one that was given here.
    @Test func anApprovalWithoutItsSignatureIsNotOurs() async throws {
        for verdict in [DecisionVerdict.approve, .deny] {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
            if verdict == .approve { try await flow.tickAndApprove() }
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path.hasPrefix("/v1/requests/"), call.method == "GET" else { return nil }
                let answer = try await hub.send(call)
                guard var row = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any] else { return answer }
                row["state"] = verdict == .approve ? "approved" : "denied"
                var resolution: [String: Any] = row["resolution"] as? [String: Any] ?? [
                    "decided_by": "device", "device": "dv_000000", "device_name": "phone", "at": 1_797_175_400_000,
                ]
                resolution["signed"] = NSNull()
                resolution["held"] = nil
                resolution["decision"] = verdict == .approve ? "approve" : "deny"
                row["resolution"] = resolution
                guard let data = try? JSONSerialization.data(withJSONObject: row) else { return answer }
                return TransportResponse(status: 200, headers: answer.headers, body: data)
            }
            await flow.reload()
            guard case .decidedElsewhere = flow.phase else { return #expect(Bool(false), "\(verdict) \(flow.phase)") }
        }
    }

    @Test func anApprovalIsNotHeldLongerAndNotDenied() async throws {
        let rig = try await Rig.live(.quiet)
        let flow = try await rig.open(rig.request(.readPulls, holdMs: 6000))
        try await flow.tickAndApprove()
        rig.wire.forget()
        await flow.hold(for: .seconds(120))
        #expect(await flow.denyAgain(note: "x") == .failed)
        #expect(rig.wire.calls.allSatisfy { !$0.hasPrefix("POST") } && left(flow) <= 6)
    }

    // MARK: Older boxes and hubs

    @Test func noUndoWithoutHoldMsOrTheHubsFeature() async throws {
        for (scene, holdMs) in [(FakeScene.quiet, nil), (.jobAsksOldHub, 6000)] as [(FakeScene, Int64?)] {
            let rig = try await Rig.live(scene)
            let flow = try await rig.open(rig.request(.readPulls, holdMs: holdMs))
            #expect(flow.request?.undoTime == nil && flow.request?.canApprove == true)
            await flow.deny(try #require(flow.request), note: nil)
            #expect(flow.undoEnds == nil)
            await flow.takeBack()
            await flow.hold(for: .seconds(120))
            #expect(await flow.denyAgain(note: "x") != .taken)
            #expect(rig.wire.calls.allSatisfy { !$0.hasSuffix("/commands") } && flow.takingBack == nil)
        }
    }
}

private final class Bodies: Sendable {
    private let bodies = Mutex<[Data]>([])
    var all: [Data] { bodies.withLock { $0 } }
    func add(_ body: Data) { bodies.withLock { $0.append(body) } }
}

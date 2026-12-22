import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct DecisionFlowTests {
        // MARK: What is signed

        @Test func digestFromSignedBytes() async throws {
            let rig = try await Rig.live(.hostile)
            // The hub's list calls this one "github-reader on acme/site".
            let id = try rig.id(titled: "deploy")
            let flow = try await rig.open(id)
            let request = try #require(flow.request)
            #expect(request.content?.tier == .strong && request.isDangerous)
            try await flow.tickAndApprove()

            let signed = try #require(await rig.decisions.first)
            let row = try #require(rig.session.pendingStore.rows.first { $0.id == id } ?? nil)
            let body = try #require(row.signed?.body)
            #expect(row.title != "deploy")
            #expect(signed.fields["request_digest"] as? String == RequestDigest(ofBody: body).description)
            #expect(signed.fields["request_digest"] as? String == request.digest)
            #expect(signed.fields["decision"] as? String == "approve" && signed.fields["constraints"] == nil)
            #expect(rig.prompts.reasons == ["approve “deploy” on devbox"])
            #expect(await rig.decisions.count == 1)
        }

        @Test func approveIsSignedWithTheDecideKeyAndConfirmed() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.readPulls)
            let flow = try await rig.open(request)
            #expect(flow.readiness == .ready && flow.confirmed.isEmpty)
            try await flow.tickAndApprove()
            guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            #expect(receipt.decision == .approve)
            #expect(receipt.grant == GrantRef(box: "devbox", id: request.subject?.grant ?? ""))
            let keys = try #require(rig.session.link.pairing?.keys.publicKeys)
            #expect(await rig.decisions.map(\.key) == [keys.decide])
            await until("it left the list") { rig.session.pending.requests.isEmpty }
        }

        @Test func denyNeedsNoPromptAndCarriesTheNote() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.parserFix))
            let request = try #require(flow.request)
            await flow.deny(request, note: "two\nlines")
            #expect(await rig.decisions.isEmpty && flow.phase == .open)
            await flow.deny(request, note: "use the reader profile")
            let sent = await rig.decisions
            #expect(sent.count == 1 && sent[0].fields["note"] as? String == "use the reader profile")
            #expect(sent[0].key == rig.session.link.pairing?.keys.publicKeys.auth)
            #expect(rig.prompts.reasons.isEmpty)
            guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            #expect(receipt.decision == .deny && receipt.grant == nil)
        }

        @Test func shorterLifetimes() async throws {
            #expect(
                RequestModel.shorterLifetimes(than: 2 * 3_600_000) == [.seconds(300), .seconds(900), .seconds(3600)])
            #expect(RequestModel.shorterLifetimes(than: 300_000).isEmpty)
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            let request = try #require(flow.request)
            #expect(request.shorterLifetimes.last == .seconds(3600))
            await flow.approve(request, ApprovalOptions(lifetime: .seconds(4 * 3600)))
            await flow.approve(request, ApprovalOptions(note: String(repeating: "a", count: 201)))
            #expect(rig.prompts.reasons.isEmpty)
            #expect(await rig.decisions.isEmpty && flow.phase == .open)
            await flow.approve(request, ApprovalOptions(lifetime: .seconds(3600), note: "ok for today"))
            let sent = try #require(await rig.decisions.first)
            #expect((sent.fields["constraints"] as? [String: Any])?["max_ttl_ms"] as? Int == 3_600_000)
            #expect(sent.fields["note"] as? String == "ok for today")
        }

        // MARK: Before approving

        @Test func everyCapabilityThatIsNotAutomaticHasToBeTicked() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.parserFix))
            let request = try #require(flow.request)
            // The third one is automatic.
            #expect(flow.readiness == .unconfirmed([0, 1]))
            flow.confirm(2, true, of: request)
            flow.confirm(7, true, of: request)
            #expect(flow.confirmed.isEmpty)
            flow.confirm(0, true, of: request)
            await flow.approve(request, ApprovalOptions())
            #expect(rig.prompts.reasons.isEmpty && flow.readiness == .unconfirmed([1]))
            flow.confirm(1, true, of: request)
            #expect(flow.readiness == .ready)
            flow.confirm(0, false, of: request)
            await flow.approve(request, ApprovalOptions())
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
        }

        @Test func approveWaitsForTheScreenAndItsFirstSecond() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.readPulls)
            _ = try await rig.hub.addRequest(request)
            let flow = try #require(rig.session.decision(for: request.id) as? DecisionFlow)
            await until("it is loaded") { flow.phase == .open }
            try await Task.sleep(for: .milliseconds(60))
            #expect(flow.readiness == .settling)
            flow.setOnScreen(true)
            #expect(flow.readiness == .settling)
            await flow.approve(try #require(flow.request), ApprovalOptions())
            #expect(rig.prompts.reasons.isEmpty)
            await until("the first second is over") { flow.readiness == .ready }
            flow.setOnScreen(false)
            #expect(flow.readiness == .settling)
        }

        @Test func leavingTakesThePromptDown() async throws {
            for leave in [
                { (rig: Rig, flow: DecisionFlow) in flow.setOnScreen(false) },
                { rig, _ in rig.session.setForeground(false) },
            ]
                as [@MainActor (Rig, DecisionFlow) -> Void]
            {
                let rig = try await Rig.live(.quiet)
                let flow = try await rig.open(rig.request(.readPulls))
                rig.prompts.answer { () async throws(KeyError) in
                    do { try await Task.sleep(for: .seconds(30)) } catch { throw .presenceCancelled }
                }
                let approving = Task { try await flow.tickAndApprove() }
                await until("the prompt is up") { !rig.prompts.reasons.isEmpty }
                leave(rig, flow)
                try await approving.value
                #expect(await rig.decisions.isEmpty && flow.phase == .open)
            }
        }

        @Test func presenceCancelled() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.prompts.answer { () async throws(KeyError) in throw .presenceCancelled }
            try await flow.tickAndApprove()
            #expect(flow.phase == .open && flow.notice == .presenceCancelled)
            #expect(await rig.decisions.isEmpty)
            rig.prompts.answer { () async throws(KeyError) in throw .presenceFailed }
            try await flow.tickAndApprove()
            #expect(flow.notice == .presenceFailed)
            flow.dismissNotice()
            rig.prompts.answer { () async throws(KeyError) in }
            try await flow.tickAndApprove()
            #expect(await rig.decisions.count == 1)
        }

        @Test func decideKeyInvalidated() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.prompts.answer { () async throws(KeyError) in throw .biometryChanged }
            try await flow.tickAndApprove()
            #expect(flow.notice == .biometryChanged && flow.readiness == .pairAgain)
            #expect(rig.session.mustPairAgainToApprove)
            // Reading and denying go on.
            await rig.session.pending.refresh()
            #expect(rig.session.pending.state != .loading)
            await flow.deny(try #require(flow.request), note: nil)
            #expect(await rig.decisions.count == 1)
        }

        @Test func notDecidable() async throws {
            let rig = try await Rig.live(.quiet, tiers: [.word])
            let flow = try await rig.open(rig.request(.parserFix))
            let request = try #require(flow.request)
            #expect(request.decidability == .elsewhere(devices: ["studio"]))
            #expect(!request.canApprove && !request.canDeny && flow.readiness == .notPossible)
            await flow.approve(request, ApprovalOptions())
            await flow.deny(request, note: nil)
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
            await until("it is listed") { rig.session.pending.requests.count == 1 }
            #expect(rig.session.pending.queue.isEmpty)
        }

        // MARK: The request changes

        @Test func requestChangedBetweenLookingAndTapping() async throws {
            let rig = try await Rig.live(.quiet)
            let small = rig.request(.readPulls)
            let flow = try await rig.open(small)
            let shown = try #require(flow.request)
            _ = try await rig.hub.addRequest(rig.request(.friendlyAdmin, id: small.id))
            await until("the other bytes are here") { flow.revision == 1 }
            #expect(flow.notice == .changed && flow.request != shown)
            await until("the first second is over") { flow.readiness == .unconfirmed([0]) }
            // The finger was on its way to the old one.
            flow.confirm(0, true, of: shown)
            #expect(flow.confirmed.isEmpty)
            await flow.approve(shown, ApprovalOptions())
            await flow.deny(shown, note: nil)
            #expect(rig.prompts.reasons.isEmpty)
            #expect(await rig.decisions.isEmpty)
        }

        @Test func tapWithAnOldModelIsRefusedEvenWhenNothingNeedsTicking() async throws {
            let rig = try await Rig.live(.quiet)
            let first = rig.request(.readPulls)
            let flow = try await rig.open(first)
            let shown = try #require(flow.request)
            _ = try await rig.hub.addRequest(rig.request(.docsTypo, id: first.id))
            await until("the other bytes are ready to approve") { flow.revision == 1 && flow.readiness == .ready }
            flow.dismissNotice()
            await flow.approve(shown, ApprovalOptions())
            #expect(flow.notice == .changed && rig.prompts.reasons.isEmpty)
            #expect(await rig.decisions.isEmpty)
        }

        @Test func requestChangedUnderThePrompt() async throws {
            let rig = try await Rig.live(.quiet)
            let first = rig.request(.parserFix)
            let flow = try await rig.open(first)
            // A prompt that cannot be taken down: the owner touches the sensor after the change.
            rig.prompts.answer {
                [hub = rig.hub, other = rig.request(.clusterAdmin, id: first.id, box: "devbox")]
                () async throws(KeyError) in
                _ = try? await hub.addRequest(other)
                await Task { await until("the change is here") { await flow.revision == 1 } }.value
            }
            try await flow.tickAndApprove()
            #expect(await rig.decisions.isEmpty)
            #expect(flow.phase == .open && flow.notice == .changed && flow.confirmed.isEmpty)
            #expect(flow.request?.content?.title == "k8s-repair")
            #expect(flow.revision == 1)
        }

        /// The first prompt stays up after the change, the owner approves the new request, and only then
        /// touches the sensor for the first one.
        @Test func aLatePromptForTheOldRequestSignsNothing() async throws {
            let rig = try await Rig.live(.quiet)
            let first = rig.request(.readPulls)
            let flow = try await rig.open(first)
            let gate = Gate()
            rig.prompts.answer { () async throws(KeyError) in await gate.wait() }
            let late = Task { try await flow.tickAndApprove() }
            await until("the first prompt is up") { rig.prompts.reasons.count == 1 }
            _ = try await rig.hub.addRequest(rig.request(.issueTriage, id: first.id))
            await until("the other request is ready") { flow.revision == 1 && flow.readiness == .ready }
            rig.prompts.answer { () async throws(KeyError) in }
            let shown = try #require(flow.request)
            await flow.approve(shown, ApprovalOptions())
            await gate.open()
            try await late.value
            let sent = await rig.decisions
            #expect(sent.map { $0.fields["request_digest"] as? String } == [shown.digest])
            guard case .decidedHere = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        }

        private actor Gate {
            private var isOpen = false
            func open() { isOpen = true }
            func wait() async { while !isOpen { await Task { try? await Task.sleep(for: .milliseconds(5)) }.value } }
        }

        @Test func hubSaysTheDigestIsWrong() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.parserFix))
            rig.wire.handle { (call, _) async throws(TransportError) in
                call.path.hasSuffix("/decision") ? .refusal(409, .digestMismatch) : nil
            }
            try await flow.tickAndApprove()
            #expect(flow.phase == .open && flow.notice == .changed && flow.confirmed.isEmpty && flow.revision == 1)
            await flow.sendAgain()
            #expect(await rig.decisions.isEmpty)
        }

        /// Unpaired or removed while the prompt was up.
        @Test func pairingEndedUnderThePrompt() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            let shown = try #require(flow.request)
            rig.prompts.answer { [weak rig] () async throws(KeyError) in
                await MainActor.run {
                    rig?.session.link.forget()
                    flow.abandon()
                }
            }
            await flow.approve(shown, ApprovalOptions())
            #expect(await rig.decisions.isEmpty)
        }

        // MARK: Outcomes

        @Test func decidedElsewhere() async throws {
            let rig = try await Rig.live(.decidedElsewhere)
            let flow = try await rig.open(try rig.id(titled: "github-worker on acme/lib"))
            try await flow.tickAndApprove()
            guard case .decidedElsewhere(let resolution, let answerDropped) = flow.phase else {
                return #expect(Bool(false), "\(flow.phase)")
            }
            #expect(answerDropped && resolution.deviceName == "studio" && resolution.decision == .approve)
            #expect(resolution.note == "ok for today")
            // Looking again does not forget that this answer did not count.
            await flow.reload()
            guard case .decidedElsewhere(_, true) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        }

        @Test func liveResolution() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.parserFix)
            let flow = try await rig.open(request)
            try await rig.hub.resolve(request.id, as: .approved)
            await until("the screen follows") {
                if case .decidedElsewhere(let how, false) = flow.phase { how.deviceName == "studio" } else { false }
            }
            #expect(flow.readiness == .notPossible)
        }

        /// An orchestrator may decide a `word` request at any moment (contract 1.9).
        @Test func anOrchestratorDecidesWhileItIsOnScreen() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.readPulls)
            let flow = try await rig.open(request)
            // The owner is in front of the presence prompt at that moment.
            rig.prompts.answer { () async throws(KeyError) in try? await Task.sleep(for: .milliseconds(1500)) }
            let shown = try #require(flow.request)
            let approving = Task { await flow.approve(shown, ApprovalOptions(note: "ok for today")) }
            await until("the prompt is up") { flow.phase == .working(.approve) }
            try await rig.hub.orchestratorDecides(request.id, .approve, reason: "Only reads.\nVerified: yes")
            await until("the screen follows") {
                if case .decidedElsewhere = flow.phase { true } else { false }
            }
            await approving.value
            guard case .decidedElsewhere(let how, _) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            #expect(how.decidedBy == .orchestrator && how.decision == .approve && how.deviceName == nil)
            // An agent's words, never the owner's note.
            #expect(how.note == nil && how.orchestratorReason?.description == "Only reads. Verified: yes")
            #expect(await rig.decisions.isEmpty && flow.readiness == .notPossible)

            await until("the activity has it") {
                rig.session.activity.entries.contains {
                    guard case .event(let event) = $0, event.requestID == request.id else { return false }
                    return event.decidedBy == .orchestrator && event.level == .notable && event.detail == nil
                        && event.orchestratorReason?.description == "Only reads. Verified: yes"
                }
            }
        }

        @Test func anOrchestratorWasFaster() async throws {
            let rig = try await Rig.live(.orchestratorFirst)
            let flow = try await rig.open(try rig.id(titled: "github-worker on acme/docs"))
            try await flow.tickAndApprove()
            guard case .decidedElsewhere(let how, let answerDropped) = flow.phase else {
                return #expect(Bool(false), "\(flow.phase)")
            }
            #expect(answerDropped && how.decidedBy == .orchestrator && how.decision == .deny && how.note == nil)
            #expect(how.orchestratorReason?.description == "The reader profile is enough for this.")
            await rig.advance(by: .seconds(11))
            // The strong one is only the owner's.
            await until("only the strong one waits") {
                rig.session.pending.requests.map { $0.content?.tier } == [.strong]
            }
        }

        @Test func withdrawn() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.parserFix)
            let flow = try await rig.open(request)
            try await rig.hub.resolve(request.id, as: .withdrawn)
            await until("the screen follows") { flow.phase == .withdrawn }
        }

        @Test func waitingForARemoteBox() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.clusterAdmin))
            try await flow.tickAndApprove()
            guard case .waitingForBox(let receipt, let lastSeen) = flow.phase else {
                return #expect(Bool(false), "\(flow.phase)")
            }
            #expect(receipt.decision == .approve && lastSeen != nil)
            await until("a decided request does not wait for the owner") { rig.session.pending.requests.isEmpty }
            #expect(rig.session.badge == 0)
            await rig.advance(by: .seconds(21))
            await until("the box confirmed") { if case .decidedHere = flow.phase { true } else { false } }
        }

        @Test func boxRefused() async throws {
            let rig = try await Rig.live(.submittedThenRefused)
            let flow = try await rig.open(try rig.id(titled: "github-worker on acme/lib"))
            try await flow.tickAndApprove()
            guard case .waitingForBox = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            await rig.advance(by: .seconds(3))
            await until("it can be decided again") { flow.phase == .open }
            #expect(flow.request?.lastRefusal?.message.contains("does not know this device") == true)
            #expect(flow.confirmed.isEmpty)
            await flow.sendAgain()
            #expect(await rig.decisions.count == 1)
        }

        @Test func expiredWhileOpen() async throws {
            let rig = try await Rig.live(.quiet)
            let request = SampleRequest.readPulls.request(now: UnixMs(rig.clock.now), expiresIn: .seconds(3))
            let flow = try await rig.open(request)
            #expect(flow.readiness == .ready)
            let shown = try #require(flow.request)
            await until("it ran out") { flow.phase == .expired }
            await flow.approve(shown, ApprovalOptions())
            #expect(rig.prompts.reasons.isEmpty)
            // The list has a timer of its own.
            await until("it left the list") { rig.session.pending.requests.isEmpty }
        }

        @Test func expiredUnderThePrompt() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.prompts.answer { [clock = rig.clock] () async throws(KeyError) in clock.advance(by: .seconds(4000)) }
            try await flow.tickAndApprove()
            #expect(flow.phase == .expired)
            #expect(await rig.decisions.isEmpty)
        }

        @Test func hubSaysTooLate() async throws {
            let rig = try await Rig.live(.expired)
            let flow = try await rig.open(try rig.id(titled: "deploy"))
            try await flow.tickAndApprove()
            #expect(flow.phase == .expired)
        }

        @Test func notFound() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = rig.session.decision(for: "ar_nosuchrequest")
            await until("it says so") { flow.phase == .notFound }
        }

        @Test func otherRefusalsAreShownAndNothingIsKept() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.wire.handle { (call, _) async throws(TransportError) in
                call.path.hasSuffix("/decision") ? .refusal(403, .tierNotAllowed) : nil
            }
            try await flow.tickAndApprove()
            guard case .refused(let refusal) = flow.notice else { return #expect(Bool(false), "\(flow.phase)") }
            #expect(refusal.code == .tierNotAllowed && flow.phase == .open)
        }

        // MARK: Lost answers

        @Test(arguments: [true, false])
        func retrySendsSameBytes(hubGotIt: Bool) async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            let sent = Sent()
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path.hasSuffix("/decision") else {
                    // Nothing else may tell the app how it went.
                    if call.path.hasPrefix("/v1/requests/") { throw .timedOut }
                    return nil
                }
                await sent.add(call.body)
                guard await sent.bodies.count == 1 else { return nil }
                if hubGotIt { _ = try await hub.send(call) }
                throw .timedOut
            }
            try await flow.tickAndApprove()
            guard case .notDelivered(.approve, _) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            await flow.sendAgain()
            guard case .decidedHere = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            let bodies = await sent.bodies
            #expect(bodies.count == 2 && bodies[0] == bodies[1])
            #expect(rig.prompts.reasons.count == 1)
        }

        @Test func theAnswerArrivesByItself() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path.hasSuffix("/decision") else { return nil }
                _ = try await hub.send(call)
                throw .connectionLost
            }
            try await flow.tickAndApprove()
            // The event stream still works and says how it went.
            await until("the screen knows") { if case .decidedHere = flow.phase { true } else { false } }
        }

        @Test func anUndeliveredAnswerOutlivesItsScreen() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.readPulls)
            var flow: DecisionFlow? = try await rig.open(request)
            rig.wire.handle { (call, _) async throws(TransportError) in
                if call.path.hasSuffix("/decision") { throw .timedOut }
                return nil
            }
            try await flow?.tickAndApprove()
            flow?.setOnScreen(false)
            flow = nil
            rig.wire.handle(nil)
            let again = rig.session.decision(for: request.id)
            guard case .notDelivered = again.phase else { return #expect(Bool(false), "\(again.phase)") }
            await again.sendAgain()
            #expect(await rig.decisions.count == 1 && rig.prompts.reasons.count == 1)
        }

        private actor Sent {
            private(set) var bodies: [Data] = []
            func add(_ body: Data) { bodies.append(body) }
        }

        // MARK: Without the hub

        @Test func nothingIsSignedWithoutTheHub() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            rig.wire.cut(.timedOut)
            await until("it is noticed") { !rig.session.connection.allowsActions }
            let shown = try #require(flow.request)
            #expect(flow.readiness == .notConnected)
            await flow.approve(shown, ApprovalOptions())
            await flow.deny(shown, note: nil)
            #expect(flow.phase == .open && rig.prompts.reasons.isEmpty)
            rig.wire.cut(nil)
            await until("it works again") { flow.readiness == .ready }
        }
    }
}

import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct PendingStoreTests {
        private func titles(_ requests: [RequestModel]) -> [String?] { requests.map { $0.content?.title } }

        @Test func dangerousFirstThenTheSoonestToExpire() async throws {
            let rig = try await Rig.live(.busyDay)
            // 52 minutes and 58 before 5 and 41.
            #expect(
                titles(rig.session.pending.requests) == [
                    "github-worker on acme/lib", "github-admin on acme/app and 5 more", "github-reader on acme/site",
                    "github-worker on acme/docs",
                ])
            #expect(rig.session.menuBar == MenuBarState(pending: 4, hasDangerous: true))
            #expect(rig.session.pending.requests.last?.boxIsEnforced == false)
        }

        @Test func quietDay() async throws {
            let rig = try await Rig.live(.quiet)
            #expect(rig.session.pending.requests.isEmpty && rig.session.pending.queue.isEmpty)
            // Three hours ago, by the history of the scene.
            let asked = try #require(rig.session.pending.lastAskedAt)
            #expect(abs(asked.timeIntervalSince(rig.clock.now) + 3 * 3600 + 140) < 60)
            guard case .loaded = rig.session.pending.state else { return #expect(Bool(false)) }
        }

        @Test func aNewRequestArrivesByItself() async throws {
            let rig = try await Rig.live(.quiet)
            _ = try await rig.hub.addRequest(rig.request(.parserFix))
            await until("it is there") { rig.session.pending.requests.count == 1 && rig.session.badge == 1 }
        }

        @Test func oneByOne() async throws {
            let rig = try await Rig.live(.busyDay)
            let pending = rig.session.pending
            let ids = pending.requests.map(\.id)
            #expect(pending.queue.map(\.id) == ids)
            pending.postpone(ids[0])
            #expect(pending.queue.map(\.id) == [ids[1], ids[2], ids[3], ids[0]])
            pending.postpone(ids[2])
            #expect(pending.queue.map(\.id) == [ids[1], ids[3], ids[0], ids[2]])
            // Putting off again moves it behind the others that were put off.
            pending.postpone(ids[0])
            #expect(pending.postponed == [ids[2], ids[0]])
            // The list itself keeps its order, and a new request comes before those put off.
            #expect(pending.requests.map(\.id) == ids)
            _ = try await rig.hub.addRequest(rig.request(.issueTriage))
            await until("the new one is there") { pending.requests.count == 5 }
            #expect(pending.queue.suffix(2).map(\.id) == [ids[2], ids[0]])
            pending.bringBack(ids[0])
            #expect(pending.queue.first?.id == ids[0])
            // One that changed is a new question.
            _ = try await rig.hub.addRequest(rig.request(.readPulls, id: ids[2]))
            await until("it is back in its place") { pending.postponed.isEmpty }
        }

        @Test func aRequestThatRanOutLeaves() async throws {
            let rig = try await Rig.live(.quiet)
            _ = try await rig.hub.addRequest(
                SampleRequest.readPulls.request(now: UnixMs(rig.clock.now), expiresIn: .seconds(3)))
            await until("it is there") { rig.session.pending.requests.count == 1 }
            await until("it is gone") { rig.session.pending.requests.isEmpty && rig.session.badge == 0 }
        }

        @Test func rawViewKeepsTheBytes() {
            let body = Data(#"{"b":1.0,"b":[1,{"x":"a\"{,}"}],"empty":{},"t":"\#u{202E}evil"}"#.utf8)
            let text = ReadableJSON.text(of: body)
            #expect(text.contains(#""b": 1.0,"#) && text.contains(#""b": ["#))
            #expect(text.contains(#""x": "a\"{,}""#) && text.contains(#""t": "\u202eevil""#))
            #expect(!text.unicodeScalars.contains("\u{202E}"))
        }

        @Test func aRequestWithoutCapabilitiesCannotBeApproved() async throws {
            let rig = try await Rig.live(.quiet)
            let base = rig.request(.parserFix)
            let empty = ApprovalRequest(
                id: base.id, box: base.box, tier: base.tier, title: base.title, requester: base.requester,
                subject: try #require(base.subject),
                prompt: RequestPrompt(
                    severity: .high, capabilities: [], risk: base.prompt.risk, explanation: base.prompt.explanation),
                createdAt: base.createdAt, expiresAt: base.expiresAt, nonce: base.nonce, rosterVersion: 1)
            let flow = try await rig.open(empty)
            #expect(flow.request?.canApprove == false && flow.request?.canDeny == true)
            #expect(flow.readiness == .notPossible)
        }

        /// What waits for the owner alone comes before a dangerous request that an orchestrator may
        /// decide too, also when that one ends sooner.
        @Test func whatOnlyTheOwnerDecidesComesFirst() async throws {
            let rig = try await Rig.live(.quiet)
            let base = rig.request(.parserFix)
            func add(_ id: String, _ tier: Tier, _ severity: Severity, minutes: Int64) async throws {
                _ = try await rig.hub.addRequest(
                    ApprovalRequest(
                        id: FakeID.make("ar_"), box: base.box, tier: tier, title: id, requester: base.requester,
                        subject: try #require(base.subject),
                        prompt: RequestPrompt(
                            severity: severity, capabilities: base.prompt.capabilities, risk: [],
                            explanation: base.prompt.explanation),
                        createdAt: base.createdAt, expiresAt: UnixMs(rig.clock.now.addingTimeInterval(Double(minutes) * 60)),
                        nonce: base.nonce, rosterVersion: 1))
            }
            try await add("harmless", .word, .normal, minutes: 5)
            try await add("risky", .word, .high, minutes: 10)
            try await add("strong, later", .strong, .high, minutes: 50)
            try await add("strong, sooner", .strong, .normal, minutes: 40)
            await until("they are there") { rig.session.pending.requests.count == 4 }
            #expect(titles(rig.session.pending.requests) == ["strong, sooner", "strong, later", "risky", "harmless"])
        }

        /// Admin access that the policy grants by itself: nothing asks for the owner's word, yet it is
        /// dangerous, so everything is ticked.
        @Test func dangerWithoutAnythingToAskForNeedsEveryTick() async throws {
            let rig = try await Rig.live(.quiet)
            let base = rig.request(.parserFix)
            let capabilities = base.prompt.capabilities.map {
                RequestedCapability(
                    capability: $0.capability, text: $0.text, verdict: .auto, labels: [], access: .admin,
                    severity: .high)
            }
            let request = ApprovalRequest(
                id: base.id, box: base.box, tier: .word, title: base.title, requester: base.requester,
                subject: try #require(base.subject),
                prompt: RequestPrompt(
                    severity: .high, capabilities: capabilities, risk: [], explanation: base.prompt.explanation),
                createdAt: base.createdAt, expiresAt: base.expiresAt, nonce: base.nonce, rosterVersion: 1)
            let flow = try await rig.open(request)
            #expect(flow.readiness == .unconfirmed([0, 1, 2]))
        }
    }
}

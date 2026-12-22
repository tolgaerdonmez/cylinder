import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct EarlierRequestsTests {
        private final class Counter: Sendable {
            private let value = Mutex(0)
            var count: Int { value.withLock { $0 } }
            func add() { value.withLock { $0 += 1 } }
        }

        private nonisolated func isPast(_ call: TransportRequest) -> Bool { call.path.contains("state=resolved") }

        /// The good bytes under a signature that is not theirs, and a title that turns around.
        private nonisolated static func forged(_ row: HubRequest) -> HubRequest {
            HubRequest(
                id: row.id, seq: row.seq, box: row.box, kind: row.kind, tier: row.tier, severity: row.severity,
                title: "\u{202E}" + row.title, requester: row.requester, state: row.state, createdAt: row.createdAt,
                expiresAt: row.expiresAt, decidable: row.decidable, resolution: row.resolution,
                signed: row.signed.map {
                    SignedObject(bodyB64: $0.bodyB64, sig: String($0.sig.reversed()), key: $0.key)
                })
        }

        /// The scene's history: approved three and five hours ago, denied yesterday, run out before.
        @Test func newestFirstWithTheAgentsWords() async throws {
            let rig = try await Rig.live(.quiet)
            await until("they are there") { !rig.session.pending.earlier.isEmpty }
            let earlier = rig.session.pending.earlier
            #expect(earlier.map(\.resolution.state) == [.approved, .approved, .denied, .expired])
            #expect(earlier.allSatisfy { $0.content?.title == $0.title })
            #expect(earlier[0].content?.explanation.what.description.contains("build cache") == true)
            #expect(earlier[0].resolution.deviceName == "studio")
            #expect(earlier[2].resolution.note == "tag it as beta first")
            #expect(earlier[3].resolution.decision == nil && earlier[3].resolution.decidedBy == .system)
        }

        @Test func oneThatIsDecidedMovesOver() async throws {
            let rig = try await Rig.live(.twoPending)
            let id = try rig.id(titled: "github-reader on acme/site")
            let flow = try await rig.open(id)
            await flow.deny(try #require(flow.request), note: "not now")
            await until("it moved") { rig.session.pending.earlier.first?.id == id }
            #expect(rig.session.pending.earlier.first?.resolution.note == "not now")
            #expect(!rig.session.pending.requests.contains { $0.id == id })
        }

        /// Without signed bytes that verify there is no agent text, only cylinder's title and the result.
        @Test func noAgentTextWithoutASignature() async throws {
            let rig = try await Rig.live(.quiet)
            // The real page first. Else it may still be on its way, and arrive as the newest one.
            await until("the real ones are there") { !rig.session.pending.earlier.isEmpty }
            rig.wire.handle { [self] (call, hub) async throws(TransportError) in
                guard isPast(call), let page = try? (try await hub.send(call)).decoded(RequestPage.self) else {
                    return nil
                }
                return .json(
                    RequestPage(requests: page.requests.map(Self.forged), nextBefore: page.nextBefore))
            }
            await rig.advance(by: .seconds(400))
            await rig.session.pending.refresh()
            await until("the forged ones are there") { rig.session.pending.earlier.contains { $0.content == nil } }
            for request in rig.session.pending.earlier {
                #expect(request.content == nil && !request.title.isEmpty)
                #expect(!request.title.unicodeScalars.contains("\u{202E}"))
            }
        }

        @Test func aFailedLoadTouchesNothing() async throws {
            let rig = Rig(.twoPending)
            rig.wire.handle { [self] (call, _) async throws(TransportError) in
                if isPast(call) { throw .timedOut }
                return nil
            }
            try await rig.pair()
            await rig.goLive()
            let pending = rig.session.pending
            await pending.refresh()
            #expect(pending.requests.count == 2 && pending.earlier.isEmpty && rig.session.connection == .live)
            guard case .loaded = pending.state else { return #expect(Bool(false)) }
            // It is tried again with the next look.
            rig.wire.handle(nil)
            await pending.refresh()
            await until("they are there") { !pending.earlier.isEmpty }
            // Then a break keeps them.
            rig.wire.handle { [self] (call, _) async throws(TransportError) in
                if isPast(call) { throw .timedOut }
                return nil
            }
            await rig.advance(by: .seconds(400))
            await pending.refresh()
            // The one that had five minutes ran out meanwhile.
            #expect(!pending.earlier.isEmpty && pending.requests.count == 1)
        }

        @Test func aSlowLoadHoldsNothingUp() async throws {
            let rig = Rig(.twoPending)
            rig.wire.handle { [self] (call, _) async throws(TransportError) in
                if isPast(call) { try? await Task.sleep(for: .seconds(600)) }
                return nil
            }
            try await rig.pair()
            await rig.goLive()
            await rig.session.pending.refresh()
            #expect(rig.session.pending.requests.count == 2 && rig.session.pending.earlier.isEmpty)
            await rig.session.unpair()
        }

        @Test func notLoadedWithEveryEvent() async throws {
            let rig = try await Rig.live(.twoPending)
            await until("they are there") { !rig.session.pending.earlier.isEmpty }
            let calls = Counter()
            rig.wire.handle { [self] (call, _) async throws(TransportError) in
                if isPast(call) { calls.add() }
                return nil
            }
            for _ in 0..<5 { await rig.session.pending.refresh() }
            _ = try await rig.hub.addRequest(rig.request(.issueTriage))
            await until("the new one is there") { rig.session.pending.requests.count == 3 }
            #expect(calls.count == 0)
        }

        @Test func goneWithThePairing() async throws {
            let rig = try await Rig.live(.quiet)
            await until("they are there") { !rig.session.pending.earlier.isEmpty }
            await rig.session.unpair()
            #expect(rig.session.pending.earlier.isEmpty)
        }
    }
}

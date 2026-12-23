import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    /// One Face ID for the approvals of five minutes, on an iPhone only.
    @MainActor
    @Suite struct PresenceTests {
        private func approve(_ rig: Rig) async throws {
            let flow = try await rig.open(rig.request(.parserFix))
            try await flow.tickAndApprove()
            flow.setOnScreen(false)
        }

        @Test func oneFaceForSeveralApprovalsEachSigned() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            let presence = rig.session.presence
            // Pairing asked for Face ID too. That was for pairing.
            #expect(presence.canRemember && presence.willAsk)
            let start = rig.clock.now
            try await approve(rig)
            // The clock of the rig runs.
            let end = try #require(presence.rememberedUntil)
            #expect((300..<310).contains(end.timeIntervalSince(start)))
            rig.clock.advance(by: .seconds(200))
            try await approve(rig)
            // The later approval did not move it.
            #expect(presence.rememberedUntil == end)
            #expect(rig.prompts.reasons.count == 1)
            let decisions = await rig.decisions
            #expect(Set(decisions.map(\.sig)).count == 2 && Set(decisions.map(\.bodyB64)).count == 2)
            #expect(Set(decisions.map(\.key)) == [rig.session.link.pairing?.keys.publicKeys.decide])
            rig.clock.advance(by: .seconds(100))
            try await approve(rig)
            #expect(rig.prompts.reasons.count == 2)
        }

        @Test func aMacAsksEveryTime() async throws {
            let rig = try await Rig.live(.quiet, platform: .macos, lockWatch: PlayedLock())
            #expect(!rig.session.presence.canRemember)
            for _ in 0..<2 { try await approve(rig) }
            #expect(rig.prompts.reasons.count == 2 && rig.session.presence.willAsk)
        }

        /// An app whose screens are not made for it passes no lock watch.
        @Test func withoutALockWatchEveryApprovalAsks() async throws {
            let rig = try await Rig.live(.quiet)
            #expect(!rig.session.presence.canRemember)
            for _ in 0..<2 { try await approve(rig) }
            #expect(rig.prompts.reasons.count == 2 && rig.session.presence.willAsk)
        }

        @Test func theOwnerEndsIt() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            try await approve(rig)
            rig.session.presence.forget()
            #expect(rig.session.presence.willAsk)
            #expect(rig.session.link.pairing?.keys.presenceMemory?.remaining == nil, "gone from the key too")
            try await approve(rig)
            #expect(rig.prompts.reasons.count == 2)
        }

        @Test func theLockEndsIt() async throws {
            let lock = PlayedLock()
            let rig = try await Rig.live(.quiet, lockWatch: lock)
            try await approve(rig)
            rig.session.setForeground(false)
            #expect(lock.isWatching && !rig.session.presence.willAsk)
            lock.onLock()
            #expect(rig.session.presence.willAsk)
            #expect(rig.session.link.pairing?.keys.presenceMemory?.remaining == nil)
            await rig.goLive()
            #expect(!lock.isWatching)
            try await approve(rig)
            #expect(rig.prompts.reasons.count == 2)
        }

        @Test func aShortLookAtAnotherAppKeepsIt() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            try await approve(rig)
            rig.session.setForeground(false)
            rig.clock.advance(by: .seconds(20))
            await rig.goLive()
            try await approve(rig)
            #expect(rig.prompts.reasons.count == 1)
        }

        /// Asleep in the background the app cannot tell whether the phone was locked.
        @Test func whatNobodyWatchedEndsIt() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            try await approve(rig)
            rig.session.setForeground(false)
            rig.clock.advance(by: .seconds(60))
            await rig.goLive()
            #expect(rig.session.presence.willAsk)

            let lock = PlayedLock()
            lock.isBlind = true
            let other = try await Rig.live(.quiet, lockWatch: lock)
            try await approve(other)
            other.session.setForeground(false)
            #expect(other.session.presence.willAsk)
        }

        @Test func theEndOfThePairingEndsIt() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            try await approve(rig)
            let memory = try #require(rig.session.link.pairing?.keys.presenceMemory)
            await rig.session.unpair()
            #expect(memory.remaining == nil && rig.session.presence.willAsk && !rig.session.presence.canRemember)
        }

        /// The first second, the ticks and the checks stay as they are. Only the face is not asked for.
        @Test func nothingElseGetsEasier() async throws {
            let rig = try await Rig.live(.hostile, lockWatch: PlayedLock())
            try await approve(rig)
            let before = await rig.decisions.count
            let request = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(request)
            let flow = try #require(rig.session.decision(for: request.id) as? DecisionFlow)
            await until("it is loaded") { flow.phase == .open }
            flow.tickAll()
            await flow.approve(try #require(flow.request), ApprovalOptions())
            flow.setOnScreen(true)
            await flow.approve(try #require(flow.request), ApprovalOptions())
            for bad in rig.session.pending.requests where !bad.canApprove {
                let flow = try await rig.open(bad.id)
                await flow.approve(bad, ApprovalOptions())
            }
            #expect(await rig.decisions.count == before)
        }

        @Test func aCancelledFaceIsNotRemembered() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            rig.prompts.answer { () async throws(KeyError) in throw .presenceCancelled }
            let flow = try await rig.open(rig.request(.readPulls))
            await flow.approve(try #require(flow.request), ApprovalOptions())
            #expect(flow.notice == .presenceCancelled && rig.session.presence.willAsk)
        }
    }
}

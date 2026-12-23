import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct GrantsTests {
        private let remote = GrantRef(box: "harbor", id: "g_12cc")
        private let parent = GrantRef(box: "devbox", id: "g_7c1e")

        private func ending(_ rig: Rig, _ ref: GrantRef) -> GrantEnding? {
            rig.session.grants.grants.first { $0.id == ref }?.ending
        }

        @Test func orderCountsAndGroups() async throws {
            let rig = try await Rig.live(.busyDay)
            let grants = rig.session.grants
            let tiers = grants.grants.map(\.tier)
            #expect(
                tiers == tiers.filter { $0 == .strong } + tiers.filter { $0 == .word } + tiers.filter { $0 == .auto })
            #expect(grants.counts == TierCounts(auto: 32, word: 2, strong: 1))
            #expect(grants.grants.count == 35)
            // The 31 read-only grants are one line.
            #expect(grants.automaticByProfile.map(\.profile) == ["github-reader", "github-worker"])
            #expect(grants.automaticByProfile.first?.grants.count == 31)
            // What the agent said, and cylinder's plain words.
            let strong = try #require(grants.grants.first)
            #expect(strong.explanation != nil && strong.capabilities.allSatisfy { !$0.text.isEmpty })
            #expect(strong.deviceName == "studio")
            #expect(grants.grants.last?.explanation == nil)
            // Asked for, and used from 100 seconds later on: two times that are not mixed up.
            #expect(grants.grants.contains { $0.startedAt?.timeIntervalSince($0.createdAt) == 100 })
        }

        @Test func endingNamesWhatEndsWithIt() async throws {
            let rig = try await Rig.live(.quiet)
            let ended = rig.session.grants.endingWith(parent)
            #expect(Set(ended.map(\.id)) == ["g_auto0", "g_auto1"])
            #expect(rig.session.grants.endingWith(remote).isEmpty)
            await rig.session.grants.end(parent)
            #expect(ending(rig, parent) == .ended)
            await until("the others are gone") { !rig.session.grants.grants.contains { ended.contains($0.id) } }
            // The result stays until the owner looks again.
            #expect(rig.session.grants.grants.first { $0.id == parent }?.state == .ended)
            await rig.session.grants.refresh()
            #expect(!rig.session.grants.grants.contains { $0.id == parent })
            let command = try #require(await rig.hub.receivedCommands.first)
            #expect(command.key == rig.session.link.pairing?.keys.publicKeys.auth && rig.prompts.reasons.isEmpty)
        }

        @Test func remoteBoxNotYetReached() async throws {
            let rig = try await Rig.live(.quiet)
            await rig.session.grants.end(remote)
            guard case .waitingForBox(let lastSeen?) = ending(rig, remote) else {
                return #expect(Bool(false), "\(String(describing: ending(rig, remote)))")
            }
            #expect(lastSeen < rig.clock.now)
            await rig.session.grants.end(remote)
            #expect(await rig.hub.receivedCommands.count == 1)
            await rig.advance(by: .seconds(21))
            await until("the box ended it") { ending(rig, remote) == .ended }
        }

        @Test func refused() async throws {
            let rig = try await Rig.live(.submittedThenRefused)
            await rig.session.grants.end(parent)
            await rig.advance(by: .seconds(3))
            await until("the box said no") { if case .refused = ending(rig, parent) { true } else { false } }
            guard case .refused(let reason) = ending(rig, parent) else { return }
            #expect(reason.contains("does not know this device"))
            await rig.session.grants.refresh()
            #expect(rig.session.grants.grants.first { $0.id == parent }?.state == .active)
            // Trying again makes a new command.
            await rig.session.grants.end(parent)
            let sent = await rig.hub.receivedCommands
            #expect(sent.count == 2 && sent[0].fields["id"] as? String != sent[1].fields["id"] as? String)
        }

        @Test func aLostCommandIsSentAgainUnchanged() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path == "/v1/commands" else { return nil }
                _ = try await hub.send(call)
                throw .timedOut
            }
            await rig.session.grants.end(remote)
            guard case .failed = ending(rig, remote) else { return #expect(Bool(false)) }
            rig.wire.handle(nil)
            await rig.session.grants.end(remote)
            guard case .waitingForBox = ending(rig, remote) else { return #expect(Bool(false)) }
            let sent = await rig.hub.receivedCommands
            #expect(sent.count == 2 && sent[0] == sent[1])
        }

        @Test func offlineNothingIsSent() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.cut(.timedOut)
            await until("it is noticed") { !rig.session.connection.allowsActions }
            await rig.session.grants.end(remote)
            #expect(await rig.hub.receivedCommands.isEmpty && ending(rig, remote) == nil)
            guard case .stale(.some, _) = rig.session.grants.state else { return #expect(Bool(false)) }
            #expect(!rig.session.grants.grants.isEmpty)
        }
    }
}

import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct CacheTests {
        private func files(_ rig: Rig) throws -> [URL] {
            try FileManager.default.contentsOfDirectory(at: rig.folder, includingPropertiesForKeys: nil)
        }

        @Test func noTrustStateOnDisk() async throws {
            let rig = try await Rig.live(.busyDay)
            let flow = try await rig.open(try rig.id(titled: "github-reader on acme/site"))
            try await flow.tickAndApprove()
            rig.session.save()
            let trust = try #require(rig.session.link.pairing?.trust)
            let keys = try #require(rig.session.link.pairing?.keys.publicKeys)
            let files = try files(rig)
            #expect(files.count == 3)
            for file in files {
                let text = try String(contentsOf: file, encoding: .utf8)
                for secret in [
                    trust.ownerKey.description, trust.roster.bodyB64, "ts.net", keys.auth.description, "pr_",
                ] {
                    #expect(!text.contains(secret), "\(file.lastPathComponent) has \(secret)")
                }
                let mode = try FileManager.default.attributesOfItem(atPath: file.path())[.posixPermissions] as? Int
                #expect(mode == 0o600)
            }
        }

        @Test func theLastContentIsThereOffline() async throws {
            let rig = try await Rig.live(.twoPending)
            rig.session.save()
            let (requests, grants) = (rig.session.pending.requests, rig.session.grants.grants.map(\.id))
            let entries = rig.session.activity.entries
            rig.wire.cut(.timedOut)
            rig.session = rig.newSession()
            await rig.session.start()
            #expect(rig.session.pending.requests == requests && rig.session.grants.grants.map(\.id) == grants)
            #expect(rig.session.activity.entries == entries && rig.session.roster.boxes.count == 3)
            rig.session.setForeground(true)
            await until("it says that it is old") {
                if case .stale(.some, _) = rig.session.pending.state { true } else { false }
            }
            // Readable, and nothing can be decided.
            let flow = try await rig.open(requests[1].id)
            #expect(flow.readiness == .notConnected)
            await flow.deny(try #require(flow.request), note: nil)
            #expect(await rig.decisions.isEmpty)
        }

        /// Another program writes a cache with its own owner, hub, boxes and requests.
        @Test func editedPreferencesAndCache() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.save()
            let trust = try #require(rig.session.link.pairing?.trust)
            let id = trust.deviceID
            let other = try await Rig.live(.twoPending)
            let forged = other.session.pendingStore.rows
            let file = rig.folder.appending(path: "snapshot-v1.json")
            var fields = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
            fields["requests"] = try JSONSerialization.jsonObject(with: ContractJSON.encoder().encode(forged))
            fields["owner_key"] = await other.hub.ownerKey.description
            fields["hub_urls"] = ["https://evil.example-tailnet.ts.net"]
            try JSONSerialization.data(withJSONObject: fields).write(to: file)
            try Data(#"{"v":1,"shows_details":true,"posted":["x"],"owner_key":"ed25519:AAAA"}"#.utf8)
                .write(to: rig.folder.appending(path: "notifications-v1.json"))

            rig.session = rig.newSession()
            await rig.session.start()
            #expect(rig.session.link.pairing?.trust == trust && rig.session.link.deviceID == id)
            #expect(rig.session.link.endpoint?.description == Rig.tailnet)
            #expect(rig.session.pending.requests.count == 2)
            #expect(rig.session.pending.requests.allSatisfy { !$0.canApprove && $0.failure != nil })
        }

        @Test func unreadableAndForeignSnapshotsAreDeleted() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.save()
            let cache = SnapshotCache(directory: rig.folder)
            let id = try #require(rig.session.link.deviceID)
            #expect(cache.load(for: id) != nil)
            #expect(cache.load(for: "dv_other") == nil && cache.load(for: id) == nil)
            try Data("{".utf8).write(to: rig.folder.appending(path: "snapshot-v1.json"))
            #expect(cache.load(for: id) == nil)
            #expect(!FileManager.default.fileExists(atPath: rig.folder.appending(path: "snapshot-v1.json").path()))
        }
    }
}

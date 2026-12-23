import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

/// The hub answers of the contract (version 1.6) decode.
@Suite struct ContractExampleTests {
    private func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try ContractJSON.decoder().decode(type, from: Data(json.utf8))
    }

    @Test func info() throws {
        let info = try decode(
            HubInfo.self,
            """
            { "protocols": ["cylinder-hub/1"], "approval": ["cylinder-approval/1"], "hub_id": "hub_2c7e91d0",
              "owner_key_fingerprint": "9b1d44c07a2e51f3", "time_ms": 1797175400000,
              "features": { "events": true, "push": false },
              "limits": { "max_body_bytes": 65536, "max_wait_s": 300, "max_page": 200, "max_skew_ms": 600000 } }
            """)
        #expect(info.limits.maxWaitS == 300)
        #expect(!info.features.push)
        // A hub of before contract 1.9 does not name it.
        #expect(!info.features.scope)
        let features = try decode(HubInfo.Features.self, #"{ "events": true, "push": false, "scope": true }"#)
        #expect(features.scope)
        // `cy-hub` before its first roster.
        let json = String(decoding: try ContractJSON.encoder().encode(info), as: UTF8.self)
        let fresh = json.replacingOccurrences(of: "\"9b1d44c07a2e51f3\"", with: "null")
        #expect(try decode(HubInfo.self, fresh).ownerKeyFingerprint == nil)
    }

    @Test func summary() throws {
        let summary = try decode(
            HubSummary.self,
            """
            { "seq": 10231, "pending": 2, "next_expiry_at": 1797178600000, "pending_by_tier": { "word": 1, "strong": 1 },
              "active_grants": { "auto": 31, "word": 2, "strong": 1 }, "roster_version": 7, "time_ms": 1797175400000 }
            """)
        #expect(summary.pendingByTier == TierCounts(word: 1, strong: 1))
    }

    @Test func requestDetail() throws {
        let request = try decode(
            HubRequest.self,
            """
            { "id": "ar_1", "seq": 10230, "box": "devbox", "kind": "grant", "tier": "strong", "severity": "high",
              "title": "github-worker on acme/lib",
              "requester": { "role": "job", "job": "fix-123", "harness": "claude-code", "parent_grant": null },
              "state": "approved", "created_at": 1797175000000, "expires_at": 1797178600000, "decidable": true,
              "resolution": { "decision": "approve", "decided_by": "owner-key", "device": "owner",
                "at": 1797175400000, "note": null, "confirmed_by_box": true,
                "signed": { "body_b64": "e30", "sig": "AA", "key": "ed25519:AA" } },
              "last_refusal": null, "signed": { "body_b64": "e30", "sig": "AA", "key": "ed25519:AA" } }
            """)
        #expect(request.resolution?.decidedBy == .ownerKey)
        #expect(request.signed?.body == Data("{}".utf8))
    }

    @Test func activity() throws {
        let page = try decode(
            ActivityPage.self,
            """
            { "items": [
                { "seq": 10231, "type": "event", "level": "attention", "at": 1797175400000, "box": "devbox",
                  "action": "grant.approved", "grant": "g_91ab", "request": "ar_1", "tier": "strong",
                  "decided_by": "device", "device": "dv_1", "job": "fix-123", "profile": "github-worker",
                  "requester": "job", "title": "approved", "detail": "by phone" },
                { "seq": 10229, "type": "rollup", "level": "routine", "from": 1797171800000, "to": 1797175400000,
                  "box": "devbox", "count": 212, "title": "212 routine events",
                  "groups": [ { "action": "lease.minted", "decided_by": null, "profile": null, "count": 12 } ] },
                { "seq": 10228, "type": "later", "anything": 1 } ],
              "next_before": 10100 }
            """)
        #expect(page.items.map(\.seq) == [10231, 10229, 10228])
        #expect(page.items[2] == .unknown(type: "later", seq: 10228))
        let again = try ContractJSON.decoder().decode(ActivityPage.self, from: ContractJSON.encoder().encode(page))
        #expect(again == page)
    }

    @Test func grants() throws {
        let page = try decode(
            GrantPage.self,
            """
            { "grants": [ { "box": "devbox", "id": "g_91ab", "seq": 10231, "state": "active", "tier": "auto",
                "title": "github-reader", "explanation": null, "summary": "grant", "job": "fix-123",
                "profile": "github-reader", "repos": ["acme/lib"], "mode": "user", "harness": "claude-code",
                "requester": "job", "parent_grant": null, "children": [], "decided_by": "policy", "device": null,
                "capabilities": [ { "capability": "github:acme/lib#contents=read", "text": "Read code in acme/lib",
                  "verdict": "auto", "labels": [], "access": "read", "severity": "normal" },
                  { "capability": "github:acme/app#contents=read", "verdict": "auto", "labels": [], "access": "read",
                    "severity": "normal" } ],
                "created_at": 1797175000000, "issued_at": 1797175420000, "last_used_at": 1797175900000,
                "idle_expires_at": 1797262300000, "max_expires_at": 1797780220000, "ending": false,
                "reported_at": 1797175900000 } ],
              "counts": { "auto": 31, "word": 2, "strong": 1 }, "next_before": null }
            """)
        #expect(page.grants[0].explanation == nil)
        #expect(page.grants[0].scope == nil && page.grants[0].command == nil)
        var row = try #require(
            JSONSerialization.jsonObject(with: ContractJSON.encoder().encode(page.grants[0])) as? [String: Any])
        row["scope"] = "once"
        row["command"] = ["git", "push"]
        let once = try ContractJSON.decoder().decode(
            HubGrant.self, from: JSONSerialization.data(withJSONObject: row))
        #expect(once.scope == .once && once.command == ["git", "push"])
        #expect(
            page.grants[0].capabilities.map(\.text) == ["Read code in acme/lib", "github:acme/app#contents=read"])
        let again = try ContractJSON.decoder().decode(GrantPage.self, from: ContractJSON.encoder().encode(page))
        #expect(again == page)
        #expect(page.grants[0].ref == GrantRef(box: "devbox", id: "g_91ab"))
    }

    @Test func rosterAndDevices() throws {
        let answer = try decode(
            RosterAnswer.self,
            """
            { "roster": { "body_b64": "e30", "sig": "AA", "key": "ed25519:AA" },
              "boxes": [ { "name": "devbox", "kind": "linux", "enforced": true, "key_fingerprint": "41c07a2e51f39b1d",
                "last_seen_at": 1797175100000, "pending": 1, "active_grants": 14, "fresh": true, "summary": null } ] }
            """)
        #expect(answer.boxes[0].fresh)
        let list = try decode(
            DeviceList.self,
            """
            { "devices": [ { "id": "dv_1", "name": "phone", "platform": "ios", "self": true,
              "key_fingerprint": "3f9c21aa07be4d10", "presence": "biometry", "tiers": ["word", "strong"],
              "added_at": 1797170000000, "last_seen_at": 1797175400000, "last_decision_at": null } ] }
            """)
        #expect(list.devices[0].isSelf)
    }
}

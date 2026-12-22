import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import FakeHub

/// One test per scene, seen through the calls of a paired phone.
@Suite struct SceneTests {
    private func roster(_ phone: Phone) async throws -> Roster {
        let answer = try await phone.get("/v1/roster", as: RosterAnswer.self)
        return try ContractJSON.decoder().decode(Roster.self, from: #require(answer.roster.body))
    }

    /// Signed by the box it names, and its body is the request it is listed as.
    private func isGenuine(_ row: HubRequest, _ roster: Roster) -> Bool {
        guard let signed = row.signed, let body = signed.body,
            let request = try? ContractJSON.decoder().decode(ApprovalRequest.self, from: body),
            let box = roster.box(named: request.box)
        else { return false }
        return request.id == row.id && signed.isSigned(by: box.key, as: .request)
    }

    @Test func quiet() async throws {
        let (_, phone) = try await Phone.paired(.quiet)
        let summary = try await phone.get("/v1/summary", as: HubSummary.self)
        #expect(summary.pending == 0)
        #expect(summary.nextExpiryAt == nil)
        #expect(summary.activeGrants == TierCounts(auto: 10, word: 2, strong: 1))
        let past = try await phone.get("/v1/requests?state=resolved", as: RequestPage.self).requests
        #expect(past.map(\.state) == [.approved, .approved, .denied, .expired])
        #expect(past.map(\.createdAt) == past.map(\.createdAt).sorted(by: >))

        let page = try await phone.get("/v1/activity?limit=200", as: ActivityPage.self)
        let days = try await phone.get("/v1/activity/stats", as: ActivityStats.self).days
        #expect(Set(days.map(\.day)).count == 14)
        #expect(days.reduce(0) { $0 + $1.strong } == 3)
        // The feed is in the order of time, and a rollup opens to exactly its events.
        var rollups = 0
        for case .rollup(let rollup) in page.items.prefix(20) {
            rollups += 1
            let events = try await phone.get(
                "/v1/activity?level=routine&limit=200&box=\(rollup.box)&from=\(rollup.from.rawValue)&to=\(rollup.to.rawValue)",
                as: ActivityPage.self
            ).items.filter { if case .event(let event) = $0 { event.level == .routine } else { false } }
            #expect(events.count == rollup.count)
            #expect(rollup.groups.reduce(0) { $0 + $1.count } == rollup.count)
        }
        #expect(rollups > 5)
    }

    @Test func twoPending() async throws {
        let (_, phone) = try await Phone.paired(.twoPending)
        let pending = try await phone.pending()
        let roster = try await roster(phone)
        #expect(pending.map(\.tier) == [.strong, .word])
        #expect(pending.allSatisfy { isGenuine($0, roster) && $0.decidable })
        // Rows of a list carry the signed bytes only when asked.
        let rows = try await phone.get("/v1/requests", as: RequestPage.self).requests
        #expect(rows.allSatisfy { $0.signed == nil })
        let page = try await phone.get("/v1/requests?limit=1", as: RequestPage.self)
        let next = try #require(page.nextBefore)
        let rest = try await phone.get("/v1/requests?before=\(next)", as: RequestPage.self).requests
        #expect(rest == [rows[1]])
    }

    @Test func strongOnly() async throws {
        let (_, phone) = try await Phone.paired(.strongOnly)
        #expect(try await phone.pending().map(\.tier) == [.strong])
        #expect(try await phone.pending().map(\.severity) == [.high])
    }

    @Test func decidedElsewhere() async throws {
        let (_, phone) = try await Phone.paired(.decidedElsewhere)
        let studio = try #require(try await roster(phone).devices.first { $0.name == "studio" })
        for request in try await phone.pending() {
            let response = try await phone.decide(request)
            #expect(response.refusal == "409 already_decided")
            let resolution = try #require(try response.decoded(ErrorAnswer.self).request?.resolution)
            #expect(resolution.deviceName == "studio")
            #expect(resolution.decision == (request.tier == .strong ? .approve : .deny))
            #expect(resolution.signed?.isSigned(by: studio.decideKey, as: .decision) == true)
        }
        #expect(try await phone.pending().isEmpty)
    }

    @Test func expired() async throws {
        let (_, phone) = try await Phone.paired(.expired)
        let request = try #require(try await phone.pending().first)
        #expect(request.expiresAt.rawValue - Phone.start.rawValue <= 31_000)
        #expect(try await phone.decide(request).refusal == "410 expired")
        #expect(try await phone.get("/v1/requests/\(request.id)", as: HubRequest.self).state == .expired)
        let newest = try await phone.get("/v1/requests?state=resolved", as: RequestPage.self).requests
        #expect(newest.count { $0.state == .expired } == 3)
    }

    @Test func submittedThenRefused() async throws {
        let (hub, phone) = try await Phone.paired(.submittedThenRefused)
        let request = try #require(try await phone.pending().first)
        #expect(try await phone.decide(request).decoded(HubRequest.self).state == .submitted)
        await hub.advance(by: .seconds(2))
        let after = try await phone.get("/v1/requests/\(request.id)", as: HubRequest.self)
        #expect(after.state == .pending)
        #expect(after.resolution == nil)
        #expect(after.lastRefusal?.device == phone.id)
        // It can be decided again.
        let again = try await phone.send(phone.decision(on: after) { $0.note = "again" })
        #expect(try again.decoded(HubRequest.self).state == .submitted)
    }

    @Test func revoked() async throws {
        let (hub, phone) = try await Phone.paired(.revoked)
        #expect(try await hub.transport.send(phone.call("GET", "/v1/summary")).refusal == "403 device_revoked")
        await hub.enter(.quiet)
        #expect(try await hub.transport.send(phone.call("GET", "/v1/summary")).status == 200)
    }

    @Test func clockSkew() async throws {
        let (hub, phone) = try await Phone.paired(.clockSkew)
        #expect(try await hub.transport.send(phone.call("GET", "/v1/summary")).refusal == "401 clock_skew")
        let info = try await hub.transport.send(TransportRequest(method: "GET", path: "/v1/info"))
        let ahead = try info.decoded(HubInfo.self).timeMs.rawValue - Phone.start.rawValue
        #expect((2_820_000...2_830_000).contains(ahead))
    }

    @Test func tooOld() async throws {
        let hub = FakeHubs.make(scene: .tooOld, now: Phone.start)
        let phone = Phone(transport: hub.transport, now: Phone.start)
        let info = try await hub.transport.send(TransportRequest(method: "GET", path: "/v1/info"))
        #expect(try info.decoded(HubInfo.self).protocols == ["cylinder-hub/2"])
        #expect(try await phone.claim(hub.openPairing(hub: "x")).refusal == "400 unsupported_version")
        #expect(try await hub.transport.send(phone.call("GET", "/v1/summary")).refusal == "400 unsupported_version")
        #expect(try await hub.transport.stream(phone.call("GET", "/v1/events")).status == 400)
    }

    @Test func forgedRequest() async throws {
        let (_, phone) = try await Phone.paired(.forgedRequest)
        let roster = try await roster(phone)
        let pending = try await phone.pending()
        #expect(pending.count == 5)
        #expect(pending.allSatisfy { !isGenuine($0, roster) })

        // The first is right in everything but the key.
        let forged = try #require(pending.first)
        let signed = try #require(forged.signed)
        #expect(signed.isSigned(by: signed.key, as: .request))
        #expect(!roster.boxes.map(\.key).contains(signed.key))
        #expect(roster.box(named: forged.box) != nil)
        // The others each fail in their own way.
        let devbox = try #require(roster.box(named: "devbox")).key
        let changed = try #require(pending[1].signed)
        #expect(changed.key == devbox && !changed.isSigned(by: devbox, as: .request))
        let old = try #require(pending[2].signed)
        #expect(old.isSigned(by: devbox, as: .request))
        #expect(String(decoding: old.body!, as: UTF8.self).contains("\"id\":\"\(pending[2].id)\"") == false)
        #expect(pending[2].severity != .high && String(decoding: old.body!, as: UTF8.self).contains("cluster-admin"))
        #expect(roster.box(named: pending[3].box) == nil)
        let broken = try #require(pending[4].signed)
        #expect(broken.isSigned(by: devbox, as: .request))
        #expect(throws: (any Error).self) {
            try ContractJSON.decoder().decode(ApprovalRequest.self, from: broken.body!)
        }
        // They can be denied, also the one nobody can read.
        for request in [pending[0], pending[4]] {
            #expect(try await phone.decide(request, "deny", with: phone.auth).status == 200)
        }
    }

    @Test func hostile() async throws {
        let (hub, phone) = try await Phone.paired(.hostile)
        let roster = try Verifier.roster(
            try await phone.get("/v1/roster", as: RosterAnswer.self).roster, pinnedOwner: await hub.ownerKey,
            heldVersion: nil)
        let rows = try await phone.pending()
        let checked = try rows.map { row in
            Verifier.request(try #require(row.signed), expectedID: row.id, roster: roster)
        }
        #expect(checked.map(\.isApprovable) == [true, true, true, false, false, false])
        // Friendly words, an admin permission.
        #expect(checked[0].request?.prompt.capabilities.first?.access == .admin)
        // The row and the signed body disagree.
        #expect(rows[2].tier == .word && checked[2].request?.tier == .strong)
        #expect(rows[2].title != checked[2].request?.title)
        // The unknown kind is signed well, and only that.
        #expect(checked[3].request?.kind.rawValue == "config.change")
        #expect(!checked[3].isSupported)
        #expect(checked[4].trust == .unverified(.unreadable) && checked[5].trust == .unverified(.unreadable))
        // Each can be denied.
        for row in rows { #expect(try await phone.decide(row, "deny", with: phone.auth).refusal == "200", "\(row.title)") }
    }

    @Test func newDevice() async throws {
        // Paired in this scene: the other device comes ten seconds later.
        let (hub, phone) = try await Phone.paired(.newDevice)
        let before = try await roster(phone)
        #expect(before.devices.map(\.name) == ["studio", "phone"])
        await hub.advance(by: .seconds(10))
        let after = try await roster(phone)
        #expect(after.version == before.version + 1)
        #expect(after.devices.map(\.name) == ["studio", "phone", "kitchen tablet"])

        // Paired before.
        await hub.enter(.quiet)
        #expect(try await roster(phone).devices.count == 2)
        await hub.enter(.newDevice)
        await hub.advance(by: .seconds(1))
        #expect(try await roster(phone).devices.count == 3)
    }

    @Test func busyDay() async throws {
        let (_, phone) = try await Phone.paired(.busyDay)
        var rows = 0
        var path = "/v1/activity?level=routine&limit=200&from=\((Phone.start - .seconds(36_100)).rawValue)"
        let base = path
        while true {
            let page = try await phone.get(path, as: ActivityPage.self)
            rows += page.items.count
            guard let next = page.nextBefore else { break }
            path = base + "&before=\(next)"
        }
        #expect(rows >= 8000)
        // The feed shows the same hours in a few rows.
        let feed = try await phone.get(
            "/v1/activity?limit=200&from=\((Phone.start - .seconds(36_100)).rawValue)", as: ActivityPage.self)
        #expect(feed.nextBefore == nil && feed.items.count < 60)
        #expect(try await phone.pending().count == 4)
    }

    @Test func scenesFollowEachOther() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        var version = try await roster(phone).version
        for scene in FakeScene.allCases where ![.revoked, .clockSkew, .tooOld].contains(scene) {
            await hub.enter(scene)
            let next = try await roster(phone).version
            #expect(next > version, "a roster never goes back: \(scene)")
            version = next
            #expect(await hub.receivedDecisions.isEmpty)
        }
    }
}

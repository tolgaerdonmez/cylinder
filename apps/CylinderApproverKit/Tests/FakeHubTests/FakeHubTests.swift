import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import FakeHub

/// The state machine: pair, decide, end a grant, and what it refuses.
@Suite struct FakeHubTests {
    // MARK: Pairing

    @Test func pairing() async throws {
        let hub = FakeHubs.make(scene: .quiet, now: Phone.start)
        let phone = Phone(transport: hub.transport, now: Phone.start)
        let offer = await hub.openPairing(hub: "http://127.0.0.1:7727")
        #expect(offer.ownerFingerprint == (await hub.ownerKey.fingerprint))

        let claimed = try await phone.claim(offer).decoded(PairingStatus.self)
        #expect(claimed.state == .claimed)
        #expect(claimed.deviceId == phone.id)
        // Not a device yet.
        #expect(try await phone.transport.send(phone.call("GET", "/v1/summary")).refusal == "401 unauthenticated")

        async let waiting = phone.get("/v1/pair/\(offer.id)?wait=25", as: PairingStatus.self)
        try await hub.confirmPairing(offer.id, tiers: [.word])
        let confirmed = try await waiting
        #expect(confirmed.state == .confirmed)
        let owner = try #require(confirmed.ownerKey)
        #expect(owner.fingerprint == offer.ownerFingerprint)
        let signed = try #require(confirmed.roster)
        #expect(signed.isSigned(by: owner, as: .roster))
        let roster = try ContractJSON.decoder().decode(Roster.self, from: #require(signed.body))
        #expect(roster.device(id: phone.id)?.tiers == [.word])
        #expect(roster.hub.urls == ["http://127.0.0.1:7727"])
        #expect(roster.boxes.map(\.name) == ["devbox", "harbor", "mac"])

        // One device per offer.
        let other = Phone(transport: hub.transport, name: "other", now: Phone.start)
        #expect(try await other.claim(offer).refusal == "409 already_decided")
        let list = try await phone.get("/v1/devices", as: DeviceList.self).devices
        #expect(list.filter(\.isSelf).map(\.name) == ["phone"])
    }

    @Test func pairingRefused() async throws {
        let hub = FakeHubs.make(scene: .quiet, now: Phone.start)
        let phone = Phone(transport: hub.transport, now: Phone.start)
        let rejected = await hub.openPairing(hub: "x")
        await #expect(throws: FakeHubError.nothingToAnswer(rejected.id)) {
            try await hub.confirmPairing(rejected.id, tiers: [.word])
        }
        _ = try await phone.claim(rejected)
        try await hub.rejectPairing(rejected.id)
        #expect(try await phone.get("/v1/pair/\(rejected.id)", as: PairingStatus.self).state == .rejected)

        // A guessed secret: only the owner's machine notices.
        let real = await hub.openPairing(hub: "x")
        let guessed = PairingOffer(
            id: real.id, secret: Data(repeating: 0, count: 32), ownerFingerprint: real.ownerFingerprint,
            expiresAt: real.expiresAt, hub: real.hub)
        _ = try await phone.claim(guessed)
        #expect(try await phone.get("/v1/pair/\(real.id)", as: PairingStatus.self).state == .rejected)

        let late = await hub.openPairing(hub: "x")
        await hub.advance(by: .seconds(601))
        #expect(try await phone.claim(late).refusal == "410 expired")
        let nobody = PairingOffer(id: "pr_nobody", secret: Data(), ownerFingerprint: "", expiresAt: 0, hub: "")
        #expect(try await phone.claim(nobody).refusal == "404 not_found")
    }

    @Test func pairingAgainReplacesTheOldDevice() async throws {
        let (hub, old) = try await Phone.paired(.quiet)
        let new = Phone(transport: hub.transport, now: Phone.start)
        try await new.pair(with: hub)
        #expect(try await old.transport.send(old.call("GET", "/v1/summary")).refusal == "403 device_revoked")
        let names = try await new.get("/v1/devices", as: DeviceList.self).devices.map(\.name)
        #expect(names.sorted() == ["phone", "studio"])
    }

    @Test func removedDevices() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let events = try await phone.transport.stream(phone.call("GET", "/v1/events"))
        try await hub.removeDevice(phone.id)
        for try await _ in events.body {}  // The stream ends.
        #expect(try await phone.transport.send(phone.call("GET", "/v1/summary")).refusal == "403 device_revoked")

        let (_, leaving) = try await Phone.paired(.quiet)
        #expect(try await leaving.transport.send(leaving.call("DELETE", "/v1/devices/self")).status == 204)
        #expect(try await leaving.transport.send(leaving.call("GET", "/v1/summary")).refusal == "403 device_revoked")
    }

    // MARK: Who calls

    @Test func callsAreChecked() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        func refusal(_ request: TransportRequest) async throws -> String { try await hub.transport.send(request).refusal }
        let good = try await phone.call("GET", "/v1/summary")
        #expect(try await hub.transport.send(good).status == 200)
        #expect(try await refusal(good) == "401 replayed")
        #expect(try await refusal(TransportRequest(method: "GET", path: "/v1/summary")) == "401 unauthenticated")

        let other = try await phone.call("GET", "/v1/requests")
        #expect(
            try await refusal(TransportRequest(method: "GET", path: "/v1/roster", headers: other.headers))
                == "401 bad_signature")
        #expect(
            try await refusal(
                TransportRequest(method: "GET", path: "/v1/requests", headers: other.headers, body: Data("x".utf8)))
                == "401 bad_signature")
        #expect(
            try await refusal(phone.call("GET", "/v1/summary", at: Phone.start - .seconds(660))) == "401 clock_skew")
        #expect(try await refusal(phone.call("GET", "/v1/summary", at: UnixMs(rawValue: .max))) == "401 clock_skew")
        let stranger = Phone(transport: hub.transport, now: Phone.start)
        #expect(try await refusal(stranger.call("GET", "/v1/summary")) == "401 unauthenticated")
        #expect(try await refusal(phone.call("GET", "/v1/nothing")) == "404 not_found")
        #expect(try await refusal(phone.call("PUT", "/v1/devices/self/push")) == "501 push_unavailable")
        #expect(try await refusal(phone.call("GET", "/v1/requests?limit=0")) == "400 invalid")
    }

    @Test func onlyTheSummaryMayComeAgain() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let until = Phone.start + .seconds(3000)
        let summary = try await phone.call("GET", "/v1/summary", validUntil: until)
        #expect(try await hub.transport.send(summary).status == 200)
        await hub.advance(by: .seconds(2000))
        #expect(try await hub.transport.send(summary).status == 200)
        await hub.advance(by: .seconds(1100))
        #expect(try await hub.transport.send(summary).refusal == "401 clock_skew")

        let now = Phone.start + .seconds(3100)
        let list = try await phone.call("GET", "/v1/requests", at: now, validUntil: now + .seconds(60))
        #expect(try await hub.transport.send(list).status == 200)
        #expect(try await hub.transport.send(list).refusal == "401 replayed")
        let far = try await phone.call("GET", "/v1/summary", at: now, validUntil: now + .seconds(3700))
        #expect(try await hub.transport.send(far).refusal == "400 invalid")
    }

    // MARK: Deciding

    @Test func approve() async throws {
        let (hub, phone) = try await Phone.paired(.twoPending)
        let request = try #require(try await phone.pending().first { $0.tier == .strong })
        let before = try await phone.get("/v1/summary", as: HubSummary.self)
        let body = try phone.decision(on: request) {
            $0.constraints = ["max_ttl_ms": 3_600_000]
            $0.note = "ok for today"
        }
        let decided = try await phone.send(body).decoded(HubRequest.self)
        #expect(decided.state == .approved)
        #expect(decided.resolution?.deviceName == "phone")
        #expect(decided.resolution?.confirmedByBox == true)
        #expect(decided.resolution?.signed?.isSigned(by: phone.decide.publicKey, as: .decision) == true)

        let after = try await phone.get("/v1/summary", as: HubSummary.self)
        #expect(after.pending == before.pending - 1)
        #expect(after.activeGrants.strong == before.activeGrants.strong + 1)
        let signedBody = try #require(request.signed?.body)
        let subject = try #require(try ContractJSON.decoder().decode(ApprovalRequest.self, from: signedBody).subject)
        let grant = try await phone.get("/v1/grants/devbox/\(subject.grant)", as: HubGrant.self)
        #expect(grant.state == .active)
        #expect(grant.maxExpiresAt == Phone.start + .seconds(3600))
        #expect(grant.parentGrant == "g_7c1e")
        let news = try await phone.get("/v1/activity?level=attention", as: ActivityPage.self).items.first
        guard case .event(let event) = news else { return #expect(Bool(false), "no event") }
        #expect(event.action == "grant.approved")
        #expect(event.detail == "by phone: ok for today")

        // The same bytes again are safe, another decision is not.
        let same = try #require(await hub.receivedDecisions.first)
        #expect(try await phone.post("/v1/requests/\(request.id)/decision", same).status == 200)
        #expect(await hub.receivedDecisions.count == 2)
        #expect(try await phone.decide(request, "deny").refusal == "409 already_decided")
    }

    @Test func denyNeedsNoPresence() async throws {
        let (_, phone) = try await Phone.paired(.twoPending)
        let request = try #require(try await phone.pending().first)
        #expect(try await phone.decide(request, with: phone.auth).refusal == "403 presence_required")
        let denied = try await phone.decide(request, "deny", with: phone.auth).decoded(HubRequest.self)
        #expect(denied.state == .denied)
    }

    @Test func aLostAnswerCanBeAskedForAgain() async throws {
        let (hub, phone) = try await Phone.paired(.twoPending)
        let request = try #require(try await phone.pending().first)
        await hub.failNextCalls(1, with: .timedOut, afterHandling: true)
        await #expect(throws: TransportError.timedOut) { try await phone.decide(request) }
        let sent = try #require(await hub.receivedDecisions.first)
        let answer = try await phone.post("/v1/requests/\(request.id)/decision", sent)
        #expect(try answer.decoded(HubRequest.self).state == .approved)

        await hub.failNextCalls(2, with: .connectionRefused, afterHandling: false)
        for _ in 0..<2 {
            await #expect(throws: TransportError.connectionRefused) { try await phone.pending() }
        }
        #expect(try await phone.pending().count == 1)
    }

    /// Every bent decision is refused with the code of the real hub, and none decides anything.
    @Test func hostileDecisions() async throws {
        let (hub, phone) = try await Phone.paired(.twoPending)
        let request = try #require(try await phone.pending().first)
        let cases: [(String, (inout DecisionBody) -> Void)] = [
            ("409 digest_mismatch", { $0.requestDigest = "sha256:" + String(repeating: "0", count: 64) }),
            ("400 invalid", { $0.box = "mac" }),
            ("400 invalid", { $0.decision = "maybe" }),
            ("400 invalid", { $0.extra = "x" }),
            ("400 invalid", { $0.note = "two\nlines" }),
            ("400 invalid", { $0.note = "turned \u{202E}around" }),
            ("400 invalid", { $0.note = String(repeating: "é", count: 201) }),
            ("400 invalid", { $0.constraints = ["max_ttl_ms": 299_999] }),
            ("400 invalid", { $0.constraints = ["max_ttl_ms": .max] }),
            ("400 invalid", { $0.constraints = ["repos": 1] }),
            ("400 invalid", { $0.decision = "deny"; $0.constraints = ["max_ttl_ms": 3_600_000] }),
            ("400 unsupported_version", { $0.v = 2 }),
            ("401 bad_signature", { $0.device = "dv_0000000000000000" }),
            ("401 bad_signature", { $0.device = "owner" }),
            ("401 bad_signature", { $0.device = "dv_1" }),
            ("401 clock_skew", { $0.decidedAt = Phone.start + .seconds(86_400) }),
        ]
        for (expected, change) in cases {
            let body = try phone.decision(on: request, change)
            #expect(try await phone.send(body).refusal == expected, "\(body)")
        }
        #expect(try await phone.send(phone.decision(on: request), with: SoftKey()).refusal == "401 bad_signature")

        // A signature over other bytes, and one for another kind of object.
        let bytes = try ContractJSON.encoder().encode(phone.decision(on: request))
        let good = try await SignedObject.sign(bytes, as: .decision, with: phone.decide)
        let otherBytes = SignedObject(bodyB64: Base64URL.encode(bytes + Data(" ".utf8)), sig: good.sig, key: good.key)
        let otherDomain = try await SignedObject.sign(bytes, as: .command, with: phone.decide)
        for object in [otherBytes, otherDomain] {
            #expect(
                try await phone.post("/v1/requests/\(request.id)/decision", object).refusal == "401 bad_signature")
        }
        #expect(try await phone.post("/v1/requests/ar_nothing/decision", good).refusal == "404 not_found")
        #expect(try await phone.pending().count == 2)
        #expect(await hub.receivedDecisions.count == cases.count + 4)
    }

    @Test func aWordOnlyDevice() async throws {
        let (_, phone) = try await Phone.paired(.twoPending, tiers: [.word])
        let pending = try await phone.pending()
        #expect(pending.filter(\.decidable).map(\.tier) == [.word])
        let strong = try #require(pending.first { $0.tier == .strong })
        #expect(try await phone.decide(strong).refusal == "403 tier_not_allowed")
    }

    @Test func aRequestThatChanged() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let now = Phone.start
        _ = try await hub.addRequest(SampleRequest.readPulls.request(id: "ar_same", now: now))
        let seen = try #require(try await phone.pending().first)
        _ = try await hub.addRequest(SampleRequest.parserFix.request(id: "ar_same", now: now))
        #expect(try await phone.decide(seen).refusal == "409 digest_mismatch")
        #expect(try await phone.pending().map(\.title) == ["github-worker on acme/lib"])
    }

    @Test func resolvedWhileOpen() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        for (state, by) in [
            (RequestState.approved, DecidedBy.device), (.denied, .device), (.withdrawn, .requester), (.expired, .system),
        ] {
            let request = try await hub.addRequest(SampleRequest.issueTriage.request(now: Phone.start))
            try await hub.resolve(request.id, as: state)
            let after = try await phone.get("/v1/requests/\(request.id)", as: HubRequest.self)
            #expect(after.state == state)
            #expect(after.resolution?.decidedBy == by)
            await #expect(throws: FakeHubError.notPending(request.id)) { try await hub.resolve(request.id, as: state) }
        }
        let request = try await hub.addRequest(SampleRequest.issueTriage.request(now: Phone.start))
        await #expect(throws: FakeHubError.notAResolution(.submitted)) {
            try await hub.resolve(request.id, as: .submitted)
        }
        await #expect(throws: FakeHubError.unknownBox("nowhere")) {
            try await hub.addRequest(SampleRequest.issueTriage.request(box: "nowhere", now: Phone.start))
        }
        await hub.advance(by: .seconds(3601))
        let late = Phone.start + .seconds(3601)
        #expect(try await phone.get("/v1/requests/\(request.id)", as: HubRequest.self, at: late).state == .expired)
    }

    // MARK: Grants

    private func end(
        _ phone: Phone, _ ref: GrantRef, _ change: (inout CommandBody) -> Void = { _ in }
    ) async throws -> TransportResponse {
        var body = CommandBody(
            box: ref.box, grant: ref.id, device: phone.id, issuedAt: phone.now, expiresAt: phone.now + .seconds(600))
        change(&body)
        let signed = try await SignedObject.sign(
            ContractJSON.encoder().encode(body), as: .command, with: phone.auth)
        return try await phone.post("/v1/commands", signed)
    }

    @Test func endAGrantAndItsChildren() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let ref = GrantRef(box: "devbox", id: "g_7c1e")
        let children = try await phone.get("/v1/grants/devbox/g_7c1e", as: HubGrant.self).children
        #expect(children.count == 2)
        #expect(try await end(phone, ref).decoded(CommandStatus.self).state == .applied)
        for id in ["g_7c1e"] + children {
            #expect(try await phone.get("/v1/grants/devbox/\(id)", as: HubGrant.self).state == .ended)
        }
        #expect(try await end(phone, ref).decoded(CommandStatus.self).state == .alreadyEnded)

        // The same command again tells where it stands.
        let sent = try #require(await hub.receivedCommands.first)
        let again = try await phone.post("/v1/commands", sent).decoded(CommandStatus.self)
        #expect(again.state == .applied)
        #expect(try await phone.get("/v1/commands/\(again.id)", as: CommandStatus.self) == again)

        let active = GrantRef(box: "harbor", id: "g_12cc")
        #expect(try await end(phone, GrantRef(box: "devbox", id: "g_12cc")).refusal == "404 not_found")
        #expect(try await end(phone, active) { $0.command = "grant.extend" }.refusal == "400 unsupported_version")
        #expect(try await end(phone, active) { $0.expiresAt = phone.now + .seconds(90_000) }.refusal == "400 invalid")
        #expect(try await end(phone, active) { $0.device = "dv_1" }.refusal == "401 bad_signature")
        #expect(try await end(phone, active) { $0.id = again.id }.refusal == "401 replayed")
        #expect(
            try await end(phone, active) {
                $0.issuedAt = phone.now - .seconds(60)
                $0.expiresAt = phone.now - .seconds(1)
            }.refusal == "410 expired")
    }

    /// `harbor` contacts the hub only now and then.
    @Test func aBoxThatAnswersLate() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let command = try await end(phone, GrantRef(box: "harbor", id: "g_12cc")).decoded(CommandStatus.self)
        #expect(command.state == .queued)
        #expect(try await phone.get("/v1/grants/harbor/g_12cc", as: HubGrant.self).ending)
        let boxes = try await phone.get("/v1/roster", as: RosterAnswer.self).boxes
        #expect(boxes.map(\.fresh) == [true, false, true])

        _ = try await hub.addRequest(SampleRequest.clusterAdmin.request(now: Phone.start))
        let request = try #require(try await phone.pending().first)
        #expect(try await phone.decide(request).decoded(HubRequest.self).state == .submitted)

        await hub.advance(by: .seconds(20))
        #expect(try await phone.get("/v1/commands/\(command.id)", as: CommandStatus.self).state == .applied)
        #expect(try await phone.get("/v1/requests/\(request.id)", as: HubRequest.self).state == .approved)
        #expect(try await phone.get("/v1/roster", as: RosterAnswer.self).boxes.allSatisfy(\.fresh))
    }

    @Test func grantsAreSortedAndPaged() async throws {
        let (_, phone) = try await Phone.paired(.busyDay)
        let all = try await phone.get("/v1/grants?limit=200", as: GrantPage.self)
        #expect(all.nextBefore == nil)
        let rank: [Tier: Int] = [.strong: 0, .word: 1, .auto: 2]
        #expect(all.grants.map { rank[$0.tier]! } == all.grants.map { rank[$0.tier]! }.sorted())
        #expect(all.counts.auto == 32)
        #expect(all.grants.allSatisfy { $0.state == .active })
        var ids: [String] = []
        var path = "/v1/grants?limit=10"
        while true {
            let page = try await phone.get(path, as: GrantPage.self)
            ids += page.grants.map(\.id)
            guard let next = page.nextBefore else { break }
            path = "/v1/grants?limit=10&before=\(next)"
        }
        #expect(ids == all.grants.map(\.id))
        let word = try await phone.get("/v1/grants?tier=word&box=harbor", as: GrantPage.self).grants
        #expect(word.map(\.id) == ["g_12cc"])
    }

    // MARK: Waiting

    @Test func theSummaryWaitsForNews() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let now = try await phone.get("/v1/summary", as: HubSummary.self)
        async let news = phone.get("/v1/summary?since=\(now.seq)&wait=300", as: HubSummary.self)
        try await Task.sleep(for: .milliseconds(30))
        _ = try await hub.addRequest(SampleRequest.readPulls.request(now: Phone.start))
        #expect(try await news.pending == 1)

        let later = try await phone.get("/v1/summary", as: HubSummary.self)
        async let nothing = phone.get("/v1/summary?since=\(later.seq)&wait=300", as: HubSummary.self)
        try await Task.sleep(for: .milliseconds(30))
        await hub.advance(by: .seconds(300))
        #expect(try await nothing.seq == later.seq)
    }

    @Test func events() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let start = try await phone.get("/v1/summary", as: HubSummary.self).seq
        let stream = try await phone.transport.stream(phone.call("GET", "/v1/events"))
        #expect(stream.status == 200)
        #expect(stream.headers["Content-Type"] == "text/event-stream")
        var chunks = stream.body.makeAsyncIterator()
        func next() async throws -> String { String(decoding: try await chunks.next() ?? Data(), as: UTF8.self) }
        // A stream starts with a ping, so that a client sees at once that it is open.
        #expect(try await next().hasPrefix("event: ping\n"))

        let request = try await hub.addRequest(SampleRequest.readPulls.request(now: Phone.start))
        let first = try await next()
        #expect(first.hasPrefix("id: \(start + 1)\nevent: change\ndata: {"))
        #expect(first.hasSuffix("\n\n"))
        #expect(first.contains("\"id\":\"\(request.id)\"") && first.contains("\"topic\":\"request\""))
        #expect(try await next().contains("\"topic\":\"activity\""))
        await hub.advance(by: .seconds(20))
        #expect(try await next().hasPrefix("event: ping\ndata: {\"time_ms\":"))

        // Resuming brings what was missed, once.
        let resumed = try await phone.transport.stream(
            phone.call("GET", "/v1/events", extra: ["Last-Event-ID": String(start + 1)]))
        var rest = resumed.body.makeAsyncIterator()
        _ = try await rest.next()
        #expect(String(decoding: try await rest.next() ?? Data(), as: UTF8.self).hasPrefix("id: \(start + 2)\n"))

        // Another scene, or an id from another hub: reload.
        await hub.enter(.twoPending)
        #expect(try await next().contains("event: reset\n"))
        let foreign = try await phone.transport.stream(
            phone.call("GET", "/v1/events", extra: ["Last-Event-ID": "99999999"]))
        var reset = foreign.body.makeAsyncIterator()
        _ = try await reset.next()
        #expect(String(decoding: try await reset.next() ?? Data(), as: UTF8.self).contains("event: reset\n"))
        let refused = try await phone.transport.stream(TransportRequest(method: "GET", path: "/v1/events"))
        #expect(refused.status == 401)
    }

    // MARK: Samples

    @Test func onlyTheReversedSamplesAreUnreadable() async throws {
        let (hub, phone) = try await Phone.paired(.quiet)
        let signed = try await phone.get("/v1/roster", as: RosterAnswer.self).roster
        let roster = try Verifier.roster(signed, pinnedOwner: await hub.ownerKey, heldVersion: nil)
        for sample in SampleRequest.allCases {
            let row = try await hub.addRequest(sample.request(now: Phone.start))
            let checked = Verifier.request(try #require(row.signed), expectedID: row.id, roster: roster)
            let isReversed = sample == .reversedText || sample == .reversedCapability
            #expect(checked.isApprovable == !isReversed, "\(sample): \(checked.trust)")
            #expect((checked.trust == .unverified(.unreadable)) == isReversed, "\(sample)")
        }
        let long = SampleRequest.restartService.request(now: Phone.start).prompt.explanation
        #expect(long.what.count > 140 && long.why.count > 360)
    }
}

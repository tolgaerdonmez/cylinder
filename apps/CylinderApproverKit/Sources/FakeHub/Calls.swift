// The app-facing calls of `cylinder-hub/1` (contract 5), with the checks and their order as the
// real hub makes them.
import ApprovalProtocol
import CryptoKit
import Foundation
import HubClient

/// Hands calls to the fake without a socket.
struct InProcessTransport: HubTransport {
    let hub: FakeHub

    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse {
        let failure = await hub.nextFailure()
        if let failure, !failure.afterHandling { throw failure.error }
        let response = await hub.answer(Call(request))
        if let failure { throw failure.error }
        if Task.isCancelled { throw .cancelled }
        return response
    }

    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream {
        if let failure = await hub.nextFailure() { throw failure.error }
        return await hub.events(Call(request))
    }
}

/// A non-2xx answer (contract 5.2).
struct Refused: Error {
    let status: Int
    let code: HubErrorCode
    let message: String
    var request: HubRequest?

    init(_ status: Int, _ code: HubErrorCode, _ message: String, request: HubRequest? = nil) {
        self.status = status
        self.code = code
        self.message = message
        self.request = request
    }

    static func invalid(_ message: String) -> Refused { Refused(400, .invalid, message) }
    static func notFound(_ what: String) -> Refused { Refused(404, .notFound, "no such \(what)") }

    var response: TransportResponse {
        struct Body: Encodable {
            struct Inner: Encodable {
                let code: HubErrorCode
                let message: String
            }
            let error: Inner
            let request: HubRequest?
        }
        return .json(Body(error: .init(code: code, message: message), request: request), status: status)
    }
}

extension TransportResponse {
    static func json(_ value: some Encodable, status: Int = 200) -> TransportResponse {
        TransportResponse(
            status: status, headers: ["Content-Type": "application/json"],
            body: try! ContractJSON.encoder().encode(value))
    }
}

/// A call, taken apart.
struct Call {
    let request: TransportRequest
    /// Without `v1`, percent-decoded.
    let path: [String]
    private let query: [String: String]
    private let headers: [String: String]

    init(_ request: TransportRequest) {
        self.request = request
        let parts = URLComponents(string: request.path)
        let segments = (parts?.percentEncodedPath ?? "").split(separator: "/").map {
            String($0).removingPercentEncoding ?? ""
        }
        path = segments.first == "v1" ? Array(segments.dropFirst()) : []
        query = Dictionary(
            (parts?.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
        headers = Dictionary(
            request.headers.map { ($0.key.lowercased(), $0.value) }, uniquingKeysWith: { first, _ in first })
    }

    func header(_ name: String) -> String? { headers[name.lowercased()] }
    func query(_ name: String) -> String? { query[name].flatMap { $0.isEmpty ? nil : $0 } }

    func number(_ name: String) throws -> Int64? {
        guard let text = query(name) else { return nil }
        guard let number = Int64(text) else { throw Refused.invalid("`\(name)` is not a number") }
        return number
    }

    /// 50 unless told otherwise, at most 200.
    func limit() throws -> Int {
        let limit = try number("limit") ?? 50
        guard limit > 0 else { throw Refused.invalid("`limit` starts at 1") }
        return Int(min(limit, 200))
    }

    func wait(atMost most: Int64) throws -> Int { Int(max(0, min(try number("wait") ?? 0, most))) }

    func json<T: Decodable>(_ type: T.Type) throws -> T {
        do { return try ContractJSON.decoder().decode(type, from: request.body) } catch {
            throw Refused.invalid("the body is not what this call takes")
        }
    }
}

extension Refused {
    /// The answer of the real hub for an object that does not count.
    init(_ refusal: Refusal) {
        let (status, code): (Int, HubErrorCode) =
            switch refusal {
            case .unsupportedVersion, .unsupportedKind: (400, .unsupportedVersion)
            case .signature, .device, .owner, .mac: (401, .badSignature)
            case .presence: (403, .presenceRequired)
            case .tier: (403, .tierNotAllowed)
            case .digest: (409, .digestMismatch)
            case .decided: (409, .alreadyDecided)
            case .expired: (410, .expired)
            case .time: (401, .clockSkew)
            case .replayed: (401, .replayed)
            case .malformed, .box, .request, .constraints, .hold, .stale: (400, .invalid)
            }
        self.init(status, code, "refused: \(refusal)")
    }
}

extension FakeHub {
    func answer(_ call: Call) async -> TransportResponse {
        sweep()
        do { return try await route(call) } catch let refused as Refused { return refused.response } catch let refusal as Refusal {
            return Refused(refusal).response
        } catch {
            return Refused.invalid("\(error)").response
        }
    }

    private func route(_ call: Call) async throws -> TransportResponse {
        let method = call.request.method
        if method == "GET", call.path == ["info"] { return .json(info()) }
        try refuseIfTooOld()
        if call.path.count == 3, call.path[0] == "pair", call.path[2] == "claim", method == "POST" {
            return try claim(call, pairing: call.path[1])
        }
        if call.path.count == 2, call.path[0] == "pair", method == "GET" {
            return try await pairing(call, call.path[1])
        }
        let device = try caller(call)
        switch (method, call.path.first ?? "", call.path.count) {
        case ("GET", "summary", 1): return .json(try await summary(call))
        case ("GET", "requests", 1): return .json(try list(call, for: device))
        case ("GET", "requests", 2): return .json(view(requests[try find(call.path[1])], for: device, signed: true))
        case ("POST", "requests", 3) where call.path[2] == "decision":
            return .json(try decide(call, call.path[1], by: device))
        case ("GET", "activity", 1): return .json(try feed(call))
        case ("GET", "activity", 2) where call.path[1] == "stats": return .json(try stats(call))
        case ("GET", "grants", 1): return .json(try listGrants(call))
        case ("GET", "grants", 3):
            let ref = GrantRef(box: call.path[1], id: call.path[2])
            guard let grant = grants.first(where: { $0.ref == ref }) else { throw Refused.notFound("grant") }
            return .json(view(grant))
        case ("POST", "commands", 1): return .json(try command(call, by: device))
        case ("GET", "commands", 2):
            guard let command = commands[call.path[1]] else { throw Refused.notFound("command") }
            return .json(command.status)
        case ("GET", "roster", 1): return .json(RosterAnswer(roster: roster, boxes: boxes.map(status)))
        case ("GET", "devices", 1): return .json(DeviceList(devices: deviceList(for: device)))
        case ("DELETE", "devices", 2) where call.path[1] == "self":
            // The roster drops the device at its next change (contract 5.3).
            for index in devices.indices where devices[index].entry.id == device { devices[index].onRoster = false }
            return TransportResponse(status: 204)
        case ("PUT", "devices", 3), ("DELETE", "devices", 3):
            throw Refused(501, .pushUnavailable, "this hub has no push sender yet")
        default: throw Refused.notFound("call")
        }
    }

    private func info() -> HubInfo {
        let version = scene == .tooOld ? 2 : 1
        return HubInfo(
            protocols: ["cylinder-hub/\(version)"], approval: ["cylinder-approval/\(version)"], hubId: hubID,
            ownerKeyFingerprint: ownerKey.fingerprint!, timeMs: now,
            features: .init(events: true, push: false, scope: !isOld, partial: !isOld, undo: !isOld),
            limits: .init(maxBodyBytes: 65_536, maxWaitS: 300, maxPage: 200, maxSkewMs: Self.maxSkewMs))
    }

    /// A hub of before contract 1.9.
    private var isOld: Bool { scene == .jobAsksOldHub }

    private func refuseIfTooOld() throws {
        if scene == .tooOld {
            throw Refused(400, .unsupportedVersion, "this hub speaks cylinder-hub/2: update the app")
        }
    }

    // MARK: Who calls

    /// The id of the paired device that signed the call.
    private func caller(_ call: Call) throws -> String {
        guard let id = call.header("Cy-Device") else { throw Refused(401, .unauthenticated, "no Cy-Device header") }
        guard let index = devices.firstIndex(where: { $0.entry.id == id }) else {
            throw Refused(401, .unauthenticated, "the hub does not know this device")
        }
        try check(call, id, devices[index].entry.authKey)
        guard devices[index].onRoster, scene != .revoked else {
            throw Refused(403, .deviceRevoked, "this device was removed: wipe its keys and pair again")
        }
        devices[index].lastSeen = now
        return id
    }

    private func check(_ call: Call, _ device: String, _ key: PublicKey) throws {
        func header(_ name: String) throws -> String {
            guard let value = call.header(name) else { throw Refused(401, .unauthenticated, "no \(name) header") }
            return value
        }
        let nonce = try header("Cy-Nonce")
        let signature = try header("Cy-Signature")
        let until = call.header("Cy-Valid-Until")
        guard let time = Int64(try header("Cy-Time")).map(UnixMs.init(rawValue:)),
            until == nil || Int64(until!) != nil, Base64URL.decode(nonce)?.count == 16
        else { throw Refused.invalid("a malformed auth header") }
        let validUntil = until.flatMap { Int64($0) }.map(UnixMs.init(rawValue:))
        let request = call.request
        let bytes = AuthHeaders.signedBytes(
            method: request.method, path: request.path, time: time, nonce: nonce, validUntil: validUntil,
            body: request.body)
        guard let signature = Base64URL.decode(signature), key.verifies(signature, over: bytes) else {
            throw Refused(401, .badSignature, "the call's signature does not verify")
        }
        // Honoured only for the summary, which may then come again unchanged.
        let repeatable = request.method == "GET" && call.path == ["summary"] ? validUntil : nil
        if let repeatable, repeatable > time + .seconds(3600) { throw Refused.invalid("Cy-Valid-Until is too far ahead") }
        let latest = repeatable ?? time + .milliseconds(Self.maxSkewMs)
        guard now >= time - .milliseconds(Self.maxSkewMs), now <= latest else {
            throw Refused(401, .clockSkew, "the call's time is outside its window")
        }
        let used = "\(device) \(nonce)"
        if let before = nonces[used], repeatable == nil || before != bytes {
            throw Refused(401, .replayed, "this nonce was used before: sign the call again")
        }
        nonces[used] = bytes
    }

    // MARK: Pairing

    private func claim(_ call: Call, pairing id: String) throws -> TransportResponse {
        guard let pairing = pairings[id] else { throw Refused.notFound("pairing") }
        let claim = try call.json(PairingClaim.self)
        // Only the owner's machine knows the secret, so the hub takes a claim with a wrong MAC.
        var hasSecret = true
        do {
            try Verifier.claim(claim, pairing: id, secret: pairing.offer.secret, allowNoPresence: true)
        } catch Refusal.mac { hasSecret = false }
        let device = claim.authKey.deviceID
        switch pairing.state {
        case nil: break
        case .claimed? where pairing.claim == claim:
            return .json(PairingStatus(state: .claimed, deviceId: device))
        case .expired?: throw Refused(410, .expired, "the pairing offer ran out")
        case .rejected?: throw Refused(403, .pairingRejected, "the owner said no on the Mac")
        default: throw Refused(409, .alreadyDecided, "another device claimed this offer")
        }
        pairings[id]?.claim = claim
        guard hasSecret else {
            pairings[id]?.state = .rejected
            notice("refused a claim with a wrong MAC from \(claim.name)")
            return .json(PairingStatus(state: .claimed, deviceId: device))
        }
        pairings[id]?.state = .claimed
        notice("\(claim.name) (\(claim.platform)) claims \(id)", claimed: id)
        return .json(PairingStatus(state: .claimed, deviceId: device))
    }

    private func pairing(_ call: Call, _ id: String) async throws -> TransportResponse {
        guard let pairing = pairings[id] else { throw Refused.notFound("pairing") }
        guard let claim = pairing.claim, let device = claim.authKey.deviceID, call.header("Cy-Device") == device else {
            throw Refused(401, .unauthenticated, "this device did not claim this pairing")
        }
        try check(call, device, claim.authKey)
        let seconds = try call.wait(atMost: 60)
        let state = await wait(seconds: seconds) { () -> PairingState? in
            let state = pairings[id]?.state
            return state == .claimed ? nil : state
        }
        guard state == .confirmed else {
            return .json(PairingStatus(state: state ?? .claimed, deviceId: device))
        }
        return .json(PairingStatus(state: .confirmed, deviceId: device, ownerKey: ownerKey, roster: roster))
    }

    /// What the owner compares before saying yes.
    func claimedWords(_ id: String) -> [String]? {
        pairings[id]?.claim.flatMap {
            try? KeyCheckWords.words(for: DevicePublicKeys(auth: $0.authKey, decide: $0.decideKey, kem: $0.kemKey))
        }
    }

    // MARK: Requests

    private func find(_ id: String) throws -> Int {
        guard let index = requests.firstIndex(where: { $0.row.id == id }) else { throw Refused.notFound("request") }
        return index
    }

    /// A request as `device` sees it. `signed`: with the signed bytes of the request and its decision.
    func view(_ request: Request, for device: String?, signed: Bool) -> HubRequest {
        let row = request.row
        let me = devices.first { $0.entry.id == device }
        let resolution = row.resolution.map { found in
            Resolution(
                decision: found.decision, decidedBy: found.decidedBy, device: found.device,
                deviceName: found.device.flatMap(name),
                at: found.at, note: found.note, confirmedByBox: found.confirmedByBox,
                signed: signed ? found.signed : nil,
                held: isOld ? nil : request.held.map { .init(leftMs: max(0, $0.until.rawValue - now.rawValue)) })
        }
        return row.with(
            decidable: me?.entry.mayDecide(row.tier) ?? true, resolution: .some(resolution),
            signed: signed ? request.signed : nil)
    }

    private func list(_ call: Call, for device: String) throws -> RequestPage {
        let open: [RequestState] = [.pending, .submitted]
        let wanted: (HubRequest) -> Bool
        switch call.query("state") ?? "pending" {
        case "pending": wanted = { open.contains($0.state) }
        case "resolved": wanted = { !open.contains($0.state) }
        case "all": wanted = { _ in true }
        default: throw Refused.invalid("`state` is `pending`, `resolved` or `all`")
        }
        let include = call.query("include")
        guard include == nil || include == "signed" else { throw Refused.invalid("`include` is `signed`") }
        let box = call.query("box")
        let (page, next) = try paged(
            requests.filter { wanted($0.row) && (box == nil || $0.row.box == box) }, call, key: \.row.seq)
        return RequestPage(
            requests: page.map { view($0, for: device, signed: include == "signed") }, nextBefore: next)
    }

    /// One page, newest first by `key`.
    private func paged<T>(_ all: [T], _ call: Call, key: (T) -> Int64) throws -> ([T], next: Int64?) {
        let before = try call.number("before") ?? .max
        let limit = try call.limit()
        let rest = all.filter { key($0) < before }.sorted { key($0) > key($1) }
        let page = Array(rest.prefix(limit))
        return (page, rest.count > limit ? page.last.map(key) : nil)
    }

    private func decide(_ call: Call, _ id: String, by caller: String) throws -> HubRequest {
        let posted = try call.json(SignedObject.self)
        receivedDecisions.append(posted)
        let index = try find(id)
        let request = requests[index]
        if request.decision == posted { return view(request, for: caller, signed: true) }
        if let body = posted.body, request.undone.contains(DecisionRef.digest(ofBody: body)) {
            return view(request, for: caller, signed: true)
        }

        let roster = try verifiedRoster()
        let checked = Verifier.request(request.signed, expectedID: id, roster: roster)
        let state = request.row.state
        if isOld, let body = posted.body,
            let limits = (try? ContractJSON.decoder().decode(Decision.self, from: body))?.constraints,
            limits.scope != nil || limits.capabilities != nil
        {
            throw Refused.invalid("a constraint is not known")
        }
        let decision: Decision
        let replaces = !isOld && isLaterDenial(posted, of: request)
        if case .verified = checked.trust {
            do {
                // The deadline counted when the first denial came.
                decision = try Verifier.decision(
                    posted, for: checked, box: request.row.box, roster: roster,
                    isPending: state == .pending || state == .expired || replaces,
                    now: replaces ? request.row.createdAt : now)
            } catch {
                // Not `catch .decided`: Swift 6.3 crashes on the rest it would have to throw again.
                if error == .decided { throw decided(index, for: caller) }
                throw error
            }
        } else {
            // Whoever put a forgery into the list takes any answer to it.
            guard posted.isSigned(by: posted.key, as: .decision), let body = posted.body else {
                throw Refusal.signature
            }
            guard let read = try? ContractJSON.decoder().decode(Decision.self, from: body) else {
                throw Refused.invalid("not a decision")
            }
            guard state == .pending || state == .expired || replaces else { throw decided(index, for: caller) }
            decision = read
        }
        guard let signer = roster.roster.device(id: caller), decision.device == caller,
            [signer.authKey, signer.decideKey].contains(posted.key)
        else { throw Refused.invalid("a device posts its own decisions, not another signer's") }
        if scene == .expired, state == .pending {
            settle(index, as: .expired, Resolution(decision: nil, decidedBy: .system, at: now))
        }
        if requests[index].row.state == .expired { throw Refusal.expired }
        if scene == .orchestratorFirst, request.row.tier == .word {
            try orchestratorDecides(id, .deny, reason: "The reader profile is enough for this.")
            throw decided(index, for: caller)
        }
        // The other device was faster, by a moment.
        if scene == .decidedElsewhere {
            let approves = request.row.tier == .strong
            decideOnStudio(
                index, approves ? .approve : .deny, at: now - .seconds(12),
                note: approves ? "ok for today" : "use the reader profile")
            throw decided(index, for: caller)
        }

        requests[index].decision = posted
        requests[index].row = request.row.with(
            seq: emit(.request, request.row.box, id, "submitted"), state: .submitted,
            resolution: .some(
                Resolution(
                    decision: decision.decision, decidedBy: .device, device: caller, at: decision.decidedAt,
                    note: decision.note, confirmedByBox: false, signed: posted)))
        for index in devices.indices where devices[index].entry.id == caller { devices[index].lastDecision = now }
        notice("\(decision.decision) by \(signer.name): \(request.row.title) on \(request.row.box)")
        passOn(.boxDecides(request: id), to: request.row.box)
        return view(requests[index], for: caller, signed: true)
    }

    /// The one decision that may follow one its box holds: the same device's second denial, with the note
    /// (contract 4.2).
    private func isLaterDenial(_ posted: SignedObject, of request: Request) -> Bool {
        guard request.row.state == .submitted, request.body?.holdMs != nil,
            let first = request.decision.flatMap(Self.read), let second = Self.read(posted)
        else { return false }
        return first.decision == .deny && second.decision == .deny && first.device == second.device
            && second.decidedAt > first.decidedAt
    }

    private func decided(_ index: Int, for caller: String) -> Refused {
        let seen = view(requests[index], for: caller, signed: true)
        let who = seen.resolution?.deviceName ?? seen.resolution?.decidedBy.rawValue ?? "someone"
        let ago = max(0, now.rawValue - (seen.resolution?.at ?? now).rawValue) / 1000
        return Refused(409, .alreadyDecided, "\(seen.state) by \(who) \(ago) s ago", request: seen)
    }

    private func verifiedRoster() throws -> VerifiedRoster {
        try Verifier.roster(roster, pinnedOwner: ownerKey, heldVersion: nil)
    }

    // MARK: Commands

    private func command(_ call: Call, by caller: String) throws -> CommandStatus {
        let posted = try call.json(SignedObject.self)
        receivedCommands.append(posted)
        if let known = commands.values.first(where: { $0.signed == posted }) { return known.status }
        guard let body = posted.body, let named = try? ContractJSON.decoder().decode(Command.self, from: body) else {
            throw Refused.invalid("the command names no box")
        }
        let command: Command
        do {
            command = try Verifier.command(
                posted, box: named.box, roster: verifiedRoster(), now: now, wasHandled: { commands[$0] != nil })
        } catch Refusal.time { throw Refused.invalid("a command lives at most 24 hours") }
        guard command.device == caller else { throw Refused.invalid("a device posts its own commands") }
        if let about = command.about {
            try checkDecision(command, about, by: caller)
            return handOver(command, posted, by: caller, "\(command.command) \(about.request)")
        }
        let ref = GrantRef(box: command.box, id: command.grant ?? "")
        guard let index = grants.firstIndex(where: { $0.ref == ref }) else { throw Refused.notFound("grant") }
        grants[index].seq = emit(.grant, ref.box, ref.id, grants[index].state.rawValue)
        return handOver(command, posted, by: caller, "end \(ref.id)")
    }

    private func handOver(_ command: Command, _ posted: SignedObject, by caller: String, _ what: String) -> CommandStatus {
        commands[command.id] = SentCommand(
            body: command, signed: posted, status: CommandStatus(id: command.id, state: .queued, at: now))
        emit(.command, command.box, command.id, "queued")
        notice("\(what) on \(command.box) by \(name(of: caller) ?? caller)")
        passOn(.boxObeys(command: command.id), to: command.box)
        return commands[command.id]!.status
    }

    /// A command about a decision needs one that waits for its box or is held by it (contract 5.3).
    private func checkDecision(_ command: Command, _ about: DecisionRef, by caller: String) throws {
        if isOld { throw Refusal.unsupportedKind(command.command) }
        let index = try find(about.request)
        guard requests[index].body?.holdMs != nil else {
            throw Refused.invalid("\(command.box) does not hold decisions")
        }
        guard requests[index].row.state == .submitted, let held = requests[index].decision,
            held.body.map(DecisionRef.digest) == about.digest
        else {
            throw Refused(
                409, .notHeld, "no such answer waits or is held",
                request: view(requests[index], for: caller, signed: true))
        }
        let roster = try verifiedRoster()
        let checked = Verifier.request(requests[index].signed, expectedID: about.request, roster: roster)
        try Verifier.command(command, about: held, for: checked, roster: roster)
    }

    // MARK: Reports

    private func summary(_ call: Call) async throws -> HubSummary {
        let since = try call.number("since")
        let seconds = try call.wait(atMost: 300)
        if let since, seconds > 0 { _ = await wait(seconds: seconds) { seq != since ? true : nil } }
        let pending = requests.map(\.row).filter { $0.state == .pending }
        return HubSummary(
            seq: seq, pending: pending.count, nextExpiryAt: pending.map(\.expiresAt).min(),
            pendingByTier: counts(pending.map(\.tier)), activeGrants: activeGrants,
            rosterVersion: currentRosterVersion, timeMs: now)
    }

    private func counts(_ tiers: [Tier]) -> TierCounts {
        func count(_ tier: Tier) -> Int { tiers.count { $0 == tier } }
        return TierCounts(auto: count(.auto), word: count(.word), strong: count(.strong))
    }

    private var activeGrants: TierCounts { counts(grants.filter { $0.state == .active }.map(\.tier)) }

    private func listGrants(_ call: Call) throws -> GrantPage {
        let state = call.query("state") ?? "active"
        guard state == "active" || state == "all" else { throw Refused.invalid("`state` is `active` or `all`") }
        let (box, tier) = (call.query("box"), call.query("tier"))
        let found = grants.filter {
            (state == "all" || $0.state == .active) && (box == nil || $0.box == box)
                && (tier == nil || $0.tier.rawValue == tier)
        }
        // `strong`, `word`, `auto`, then newest first: the page key carries the tier too.
        let (page, next) = try paged(found, call) { grant in
            (grant.tier == .strong ? 3 : grant.tier == .word ? 2 : 1) << 48 + grant.seq
        }
        return GrantPage(grants: page.map(view), counts: activeGrants, nextBefore: next)
    }

    private func view(_ grant: FakeGrant) -> HubGrant {
        let box = boxes.first { $0.name == grant.box }
        return HubGrant(
            box: grant.box, id: grant.id, seq: grant.seq, state: grant.state, tier: grant.tier, title: grant.title,
            explanation: grant.explanation,
            summary: "grant for `\(grant.job ?? "?")` on box `\(grant.box)` (user mode): \(grant.title)", job: grant.job,
            profile: grant.profile, repos: grant.repos, mode: grant.mode, harness: grant.harness,
            requester: grant.requester, parentGrant: grant.parent,
            children: grants.filter { $0.box == grant.box && $0.parent == grant.id }.map(\.id),
            decidedBy: grant.decidedBy, device: grant.device, capabilities: grant.capabilities,
            createdAt: grant.createdAt, issuedAt: grant.issuedAt, lastUsedAt: grant.lastUsedAt,
            idleExpiresAt: grant.idleExpiresAt, maxExpiresAt: grant.maxExpiresAt,
            ending: grant.state == .active
                && commands.values.contains {
                    $0.status.state == .queued && $0.body.box == grant.box && $0.body.grant == grant.id
                },
            reportedAt: box.map(lastSeen) ?? now, scope: grant.scope, command: grant.command,
            // `harbor` runs a cylinder of before contract 1.11.
            refused: grant.box == "harbor" ? nil : grant.refused,
            decidedAt: grant.box == "harbor" ? nil : grant.decidedAt ?? grant.issuedAt)
    }

    private func lastSeen(_ box: Box) -> UnixMs { box.delay == nil ? now : box.lastSeen }

    private func status(_ box: Box) -> BoxStatus {
        BoxStatus(
            name: box.name, kind: box.kind, enforced: box.enforced, keyFingerprint: box.key.publicKey.fingerprint!,
            lastSeenAt: lastSeen(box), pending: requests.count { $0.row.box == box.name && $0.row.state == .pending },
            activeGrants: grants.count { $0.box == box.name && $0.state == .active },
            fresh: lastSeen(box) > now - .seconds(180))
    }

    private func deviceList(for caller: String) -> [DeviceStatus] {
        devices.filter(\.onRoster).map { device in
            let entry = device.entry
            return DeviceStatus(
                id: entry.id, name: entry.name, platform: entry.platform, isSelf: entry.id == caller,
                keyFingerprint: entry.authKey.fingerprint ?? "", presence: entry.presence, tiers: entry.tiers,
                addedAt: entry.addedAt, lastSeenAt: device.lastSeen, lastDecisionAt: device.lastDecision)
        }
    }

    private func feed(_ call: Call) throws -> ActivityPage {
        let level = call.query("level") ?? "notable"
        guard ["attention", "notable", "routine"].contains(level) else {
            throw Refused.invalid("`level` is `attention`, `notable` or `routine`")
        }
        let (box, job, profile) = (call.query("box"), call.query("job"), call.query("profile"))
        let from = try call.number("from") ?? .min
        let to = try call.number("to") ?? .max
        let found = activity.filter {
            (box == nil || $0.box == box) && (job == nil || $0.job == job) && (profile == nil || $0.profile == profile)
                && $0.at.rawValue >= from && $0.at.rawValue < to
        }
        var items: [ActivityItem]
        switch level {
        case "routine": items = found.map(ActivityItem.event)
        case "attention": items = found.filter { $0.level == .attention }.map(ActivityItem.event)
        default:
            items = found.filter { $0.level != .routine }.map(ActivityItem.event)
            items += rollups(found.filter { $0.level == .routine }).map(ActivityItem.rollup)
        }
        let (page, next) = try paged(items, call, key: \.seq)
        return ActivityPage(items: page, nextBefore: next)
    }

    /// One per box and hour, numbered by its newest event.
    private func rollups(_ events: [ActivityEvent]) -> [ActivityRollup] {
        struct Hour: Hashable {
            let box: String
            let hour: Int64
        }
        struct Kind: Hashable {
            let action: String
            let by: DecidedBy?
            let profile: String?
        }
        let hour: Int64 = 3_600_000
        return Dictionary(grouping: events) { Hour(box: $0.box, hour: $0.at.rawValue / hour) }.map { key, events in
            let kinds = Dictionary(grouping: events) { Kind(action: $0.action, by: $0.decidedBy, profile: $0.profile) }
            let groups = kinds.map { kind, events in
                ActivityRollup.Group(
                    action: kind.action, decidedBy: kind.by, profile: kind.profile, count: events.count)
            }
            return ActivityRollup(
                seq: events.map(\.seq).max()!, from: UnixMs(rawValue: key.hour * hour),
                to: UnixMs(rawValue: (key.hour + 1) * hour), box: key.box, count: events.count,
                title: "\(events.count) routine event\(events.count == 1 ? "" : "s")",
                groups: groups.sorted { ($0.count, $1.action, $1.profile ?? "") > ($1.count, $0.action, $0.profile ?? "") })
        }
    }

    private func stats(_ call: Call) throws -> ActivityStats {
        let days = Int(max(1, min(try call.number("days") ?? 14, 90)))
        let box = call.query("box")
        let calendar = Calendar.current
        let first = calendar.date(byAdding: .day, value: 1 - days, to: calendar.startOfDay(for: now.date))!
        let events = activity.filter { $0.at.date >= first && (box == nil || $0.box == box) }
        struct Day: Hashable {
            let day: String
            let box: String
        }
        let byDay = Dictionary(grouping: events) { event in
            let date = calendar.dateComponents([.year, .month, .day], from: event.at.date)
            return Day(day: String(format: "%04d-%02d-%02d", date.year!, date.month!, date.day!), box: event.box)
        }
        let byOwner: [DecidedBy?] = [.device, .ownerKey, .localPresence, .localPassphrase]
        let rows = byDay.map { key, events in
            func approved(_ tier: Tier) -> Int { events.count { $0.action == "grant.approved" && $0.tier == tier } }
            return DayStats(
                day: key.day, box: key.box, auto: approved(.auto), word: approved(.word), strong: approved(.strong),
                denied: events.count { $0.action == "grant.denied" }, asked: events.count { $0.action == "grant.pending" },
                endedByOwner: events.count { $0.action == "grant.ended" && byOwner.contains($0.decidedBy) })
        }
        return ActivityStats(days: rows.sorted { ($0.day, $1.box) > ($1.day, $0.box) })
    }

    // MARK: Events

    func events(_ call: Call) -> TransportStream {
        sweep()
        let device: String
        var last = seq
        do {
            try refuseIfTooOld()
            guard call.request.method == "GET", call.path == ["events"] else { throw Refused.notFound("stream") }
            device = try caller(call)
            if let resume = call.header("Last-Event-ID"), !resume.isEmpty {
                guard let id = Int64(resume) else { throw Refused.invalid("`Last-Event-ID` is a number") }
                last = id
            }
        } catch {
            let response = (error as? Refused ?? .invalid("\(error)")).response
            return TransportStream(
                status: response.status, headers: response.headers,
                body: AsyncThrowingStream { $0.yield(response.body); $0.finish() })
        }
        let (body, continuation) = AsyncThrowingStream<Data, any Error>.makeStream()
        let task = Task { await follow(device, after: last, into: continuation) }
        continuation.onTermination = { _ in task.cancel() }
        return TransportStream(
            status: 200, headers: ["Content-Type": "text/event-stream", "Cache-Control": "no-store"], body: body)
    }

    private func follow(
        _ device: String, after start: Int64, into stream: AsyncThrowingStream<Data, any Error>.Continuation
    ) async {
        struct Ping: Encodable { let timeMs: UnixMs }
        struct Reset: Encodable { let seq: Int64 }
        func text(_ value: some Encodable) -> String {
            String(decoding: try! ContractJSON.encoder().encode(value), as: UTF8.self)
        }
        func ping() { stream.yield(Data("event: ping\ndata: \(text(Ping(timeMs: now)))\n\n".utf8)) }
        var last = start
        // At once, because URLSession reports a stream as open only when its first byte arrives.
        ping()
        while !Task.isCancelled {
            // A device that is gone loses its stream; its next call says why.
            guard devices.contains(where: { $0.entry.id == device && $0.onRoster }), scene != .revoked else { break }
            if last < floor || last > seq {
                last = seq
                stream.yield(Data("id: \(last)\nevent: reset\ndata: \(text(Reset(seq: last)))\n\n".utf8))
            }
            for change in changes where change.seq > last {
                last = change.seq
                stream.yield(Data("id: \(last)\nevent: change\ndata: \(text(change))\n\n".utf8))
            }
            let known = last
            let changed = await wait(seconds: 20) { seq != known ? true : nil }
            if changed == nil, !Task.isCancelled { ping() }
        }
        stream.finish()
    }
}

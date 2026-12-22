#if os(macOS)
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import ApproverCore

/// The folder that `apps/scripts/real-hub.sh` prepared. Without it this suite does not run.
private let realBox = ProcessInfo.processInfo.environment["APPROVER_REAL_HUB"]

/// Whether that `cy` and `cy-hub` know scopes (contract 1.9).
private let knowsScopes = ProcessInfo.processInfo.environment["APPROVER_REAL_SCOPES"] == "1"
/// Whether an orchestrator approves `word` in its own name there.
private let knowsOrchestrators = ProcessInfo.processInfo.environment["APPROVER_REAL_ORCHESTRATOR"] == "1"

/// The whole way with the real `cy` and `cy-hub`. Only the keys and the owner's answers are made up.
@MainActor
@Suite(.serialized, .enabled(if: realBox != nil, "run apps/scripts/real-hub.sh"))
struct RealHubTests {
    private struct Asked: Decodable {
        let grant: String
        let request: String
    }

    /// Runs `cy --json` and gives its output, whatever it ends with.
    private func cy(_ arguments: String...) async throws -> Data {
        let process = try CyProcess(try #require(realBox) + "/cy", ["--json"] + arguments)
        var out = Data()
        for await line in process.lines { out += line }
        await process.ended()
        return out
    }

    private func ask(_ job: String) async throws -> Asked {
        let out = try await cy(
            "grant", job, "--profile", "deployer", "--what", "Deploy the shop", "--why", "You asked for the release")
        return try #require(
            try? JSONDecoder().decode(Asked.self, from: out), "\(String(decoding: out, as: UTF8.self))")
    }

    private func field(_ name: String, of grant: String) async throws -> String? {
        let shown = try await cy("grant", "show", grant)
        return (try JSONSerialization.jsonObject(with: shown) as? [String: Any])?[name] as? String
    }

    /// Pairs a new app through `cy device pair --json`. It is the device, and also the Mac that shows
    /// the code.
    private func pair(
        _ name: String, _ store: any KeyStore, _ box: String,
        transport: (@Sendable (HubEndpoint) -> any HubTransport)? = nil
    ) async throws -> (Session, CyDeviceCommand) {
        let folder = URL(filePath: box).appending(path: "app \(name)")
        let session = Session(
            SessionConfiguration(
                platform: .macos, deviceModel: "test", cacheDirectory: folder, keyStore: store, transport: transport),
            pace: Pace())
        await session.start()

        let admin = CyDeviceCommand(places: [box + "/cy"])
        let adding = Task { await admin.addDevice() }
        await until("cy shows an offer") { if case .offer = admin.phase { true } else { false } }
        guard case .offer(let link, _) = admin.phase else { throw CocoaError(.featureUnsupported) }
        await session.pairing.open(link: link, source: .pasted)
        let pairing = Task { await session.pairing.accept(deviceName: name, presence: .biometry) }
        var claimed: [String]?
        var shown: [String]?
        await until("both sides show the words") {
            if case .claimed(_, _, _, let words, _) = admin.phase { claimed = words }
            if case .keyCheck(let words, _, _) = session.pairing.phase { shown = words }
            return claimed != nil && shown != nil
        }
        #expect(claimed == shown)
        await adding.value
        await pairing.value
        #expect(session.pairing.phase == .paired)
        #expect(admin.phase == .confirmed(deviceID: try #require(session.link.deviceID)))
        session.setForeground(true)
        await until("the session is live") { session.connection == .live && session.grantsStore.asOf != nil }
        return (session, admin)
    }

    @Test func cancelledOffersAndUnknownNames() async throws {
        let admin = CyDeviceCommand(places: [try #require(realBox) + "/cy"])
        let adding = Task { await admin.addDevice() }
        await until("cy shows an offer") { if case .offer = admin.phase { true } else { false } }
        await admin.cancel()
        await adding.value
        #expect(admin.phase == .idle)
        for name in ["nobody", "--help"] {
            await admin.removeDevice(named: name)
            guard case .rejected(let reason) = admin.phase else {
                #expect(Bool(false), "\(admin.phase)")
                continue
            }
            #expect(reason.contains(name), "\(reason)")
        }
    }

    @Test func theWholeWay() async throws {
        let box = try #require(realBox)
        let prompts = Prompts()
        let store = KeyStores.inMemory { (prompt) async throws(KeyError) in try await prompts.show(prompt) }
        let (session, admin) = try await pair("test mac", store, box)

        // Approve a strong request for a shorter time.
        let first = try await ask("w1")
        await until("it arrives by itself") { session.pending.requests.contains { $0.id == first.request } }
        let flow = try #require(session.decision(for: first.request) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("it is loaded and the first second is over") { flow.isSettled }
        let request = try #require(flow.request)
        #expect(request.failure == nil && request.isDangerous && request.box == "mac")
        #expect(request.boxIsEnforced == false && !request.capabilitiesToConfirm.isEmpty)
        #expect(request.content?.explanation.what.description == "Deploy the shop")
        #expect(flow.readiness == .unconfirmed(request.capabilitiesToConfirm))
        prompts.forget()
        try await flow.tickAndApprove(ApprovalOptions(lifetime: .seconds(3600)))
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = flow.phase { true } else { false }
        }
        guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(receipt.decision == .approve && receipt.grant == GrantRef(box: "mac", id: first.grant))
        #expect(prompts.reasons.count == 1)
        _ = try await cy("grant", "resume", first.grant)
        #expect(try await field("state", of: first.grant) == "active")

        // Deny one with a note, which the agent gets.
        let second = try await ask("w2")
        let other = try #require(session.decision(for: second.request) as? DecisionFlow)
        await until("it is loaded") { other.phase == .open }
        await other.deny(try #require(other.request), note: "use the reader profile")
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = other.phase { true } else { false }
        }
        #expect(try await field("state", of: second.grant) == "denied")
        let waited = String(decoding: try await cy("grant", "wait", second.grant, "--timeout", "5s"), as: UTF8.self)
        #expect(waited.contains("use the reader profile"))
        #expect(prompts.reasons.count == 1)

        // End the grant.
        let ref = GrantRef(box: "mac", id: first.grant)
        await until("the grant is listed") { session.grants.grants.contains { $0.id == ref } }
        let grant = try #require(session.grants.grants.first { $0.id == ref })
        #expect(grant.tier == .strong && grant.explanation != nil && grant.deviceName == "test mac")
        let lifetime = try #require(grant.maxExpiresAt).timeIntervalSince(grant.createdAt)
        #expect(lifetime < 3700, "\(lifetime)")
        await session.grants.end(ref)
        await until("the box ended it", within: .seconds(60)) {
            session.grants.grants.first { $0.id == ref }?.ending == .ended
        }
        #expect(try await field("state", of: first.grant) == "ended")
        await session.activity.refresh()
        #expect(!session.activity.entries.isEmpty && !session.activity.days.isEmpty)

        // Remove the device: the hub says so, and the owner agrees.
        await admin.removeDevice(named: "test mac")
        #expect(admin.phase == .removed(name: "test mac"))
        await until("the app hears of it", within: .seconds(60)) { session.connection.saysDeviceWasRemoved }
        #expect(try await store.load() != nil)
        await session.forgetPairing()
        #expect(session.phase == .unpaired(.removedByOwner))
        #expect(try await store.load() == nil)
    }

    // MARK: An orchestrator decides

    @Test(.enabled(if: knowsOrchestrators, "with this cy only the owner decides")) func orchestratorDecides()
        async throws
    {
        let box = try #require(realBox)
        let (session, admin) = try await pair("word mac", KeyStores.inMemory { (_) async throws(KeyError) in }, box)
        for (command, verdict) in [("approve", DecisionVerdict.approve), ("deny", .deny)] {
            let asked = try await run(
                "cy", "--json", "grant", "both-\(command)", "--repo", "acme/app", "--repo", "acme/lib", "--what",
                "Change both", "--why", "They belong together")
            let fields = try answer(asked.out)
            let grant = try #require(fields["grant"] as? String)
            let request = try #require(fields["request"] as? String, "\(asked.out)")
            let flow = try #require(session.decision(for: request) as? DecisionFlow)
            flow.setOnScreen(true)
            await until("it is open") { flow.isSettled && flow.phase == .open }
            #expect(flow.request?.content?.tier == .word)
            let decided = try await run("cy", "--json", command, grant, "--reason", "Part of the plan")
            #expect(decided.code == 0 || decided.code == 3, "\(decided.out)")
            await until("the screen follows", within: .seconds(60)) {
                if case .decidedElsewhere = flow.phase { true } else { false }
            }
            guard case .decidedElsewhere(let how, false) = flow.phase else {
                #expect(Bool(false), "\(flow.phase)")
                continue
            }
            #expect(how.decidedBy == .orchestrator && how.decision == verdict && how.note == nil)
            #expect(how.orchestratorReason?.description == "Part of the plan")
        }
        await admin.removeDevice(named: "word mac")
        #expect(admin.phase == .removed(name: "word mac"))
    }

    // MARK: What a running job asks for

    /// Runs one of the script's programs with its output and exit code.
    private func run(_ program: String, _ arguments: String...) async throws -> (code: Int32, out: String) {
        let process = try CyProcess(try #require(realBox) + "/" + program, arguments)
        var lines: [String] = []
        for await line in process.lines { lines.append(String(decoding: line, as: UTF8.self)) }
        return (await process.ended(), lines.joined(separator: "\n"))
    }

    private func answer(_ text: String) throws -> [String: Any] {
        try #require(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any], "\(text)")
    }

    /// The job of `parent` asks for acme/lib and names a command; its request is opened here.
    private func jobAsks(_ parent: String, _ session: Session) async throws -> (grant: String, DecisionFlow) {
        let asked = try await run(
            "job", parent, "--json", "grant", "more", "--repo", "acme/lib", "--what", "Push the fix", "--why",
            "The bug is in acme/lib", "--", "sh", "-c", "echo ran")
        #expect(asked.code == 3, "\(asked.out)")
        let fields = try answer(asked.out)
        let grant = try #require(fields["grant"] as? String)
        let request = try #require(fields["request"] as? String, "\(asked.out)")
        let flow = try #require(session.decision(for: request) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("it is loaded and the first second is over") { flow.isSettled && flow.phase == .open }
        #expect(flow.request?.content?.command?.text == "sh -c 'echo ran'")
        #expect(flow.request?.content?.requester.parentGrant == parent)
        return (grant, flow)
    }

    /// Approves what is picked, and lets the job wait for it.
    private func approve(_ flow: DecisionFlow, _ grant: String, of parent: String) async throws -> DecisionReceipt {
        flow.tickAll()
        await until("it can be approved") { flow.readiness == .ready }
        await flow.approve(try #require(flow.request), ApprovalOptions(scope: flow.scope))
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = flow.phase { true } else { false }
        }
        guard case .decidedHere(let receipt) = flow.phase else { throw CocoaError(.featureUnsupported) }
        let waited = try await run("job", parent, "--json", "grant", "wait", grant, "--timeout", "30s")
        #expect(waited.code == 0, "\(waited.out)")
        return receipt
    }

    /// The scope and command the box signed into nothing but its report, as the app shows them.
    private func reported(_ grant: String, _ session: Session) async -> GrantModel? {
        await until("the grant is listed", within: .seconds(60)) {
            session.grants.grants.contains { $0.id.id == grant }
        }
        return session.grants.grants.first { $0.id.id == grant }
    }

    private func theJobReachesLib(_ parent: String) async throws -> Bool {
        try await run("credential", parent, "acme/lib").out.contains("password=")
    }

    /// One run: the named command starts, once, and the grant ends with it.
    private func runsOnce(_ grant: String, of parent: String) async throws {
        #expect(try await !theJobReachesLib(parent))
        let first = try await run("job", parent, "--json", "run", "--grant", grant)
        #expect(first.code == 0 && first.out == "ran", "\(first)")
        #expect(try await field("state", of: grant) == "ended")
        let second = try await run("job", parent, "--json", "run", "--grant", grant)
        #expect(second.code == 1, "\(second)")
        let refusal = try answer(second.out)["error"] as? [String: Any]
        #expect(refusal?["code"] as? String == "grant.inactive", "it ended with its run: \(second.out)")
    }

    private func startJob() async throws -> String {
        let started = try await run("cy", "--json", "grant", "fix-1", "--repo", "acme/app")
        #expect(started.code == 0, "\(started.out)")
        return try #require(try answer(started.out)["grant"] as? String)
    }

    @Test(.enabled(if: knowsScopes, "this cy knows no scopes")) func scopes() async throws {
        let box = try #require(realBox)
        let (session, admin) = try await pair("scope mac", KeyStores.inMemory { (_) async throws(KeyError) in }, box)
        let job = try await startJob()

        let (once, first) = try await jobAsks(job, session)
        #expect(first.scope == .once && first.request?.scopes?.choices == [.once, .job])
        #expect(first.request?.scopes?.isSent == true)
        #expect(try await approve(first, once, of: job).scope == .once)
        let one = await reported(once, session)
        #expect(one?.scope == .once && one?.command?.text == "sh -c 'echo ran'" && one?.parent?.id == job)
        try await runsOnce(once, of: job)
        await until("the app sees it ended", within: .seconds(60)) {
            !session.grants.grants.contains { $0.id.id == once }
        }

        let (wide, second) = try await jobAsks(job, session)
        #expect(second.scope == .once)
        second.pick(.job, of: try #require(second.request))
        #expect(try await approve(second, wide, of: job).scope == .job)
        #expect(await reported(wide, session)?.scope == .job)
        // With the lease the job always had.
        #expect(try await theJobReachesLib(job))
        #expect(session.grants.endingWith(GrantRef(box: "mac", id: job)).map(\.id).contains(wide))
        _ = try await cy("grant", "end", job)
        #expect(try await field("state", of: wide) == "ended")
        await admin.removeDevice(named: "scope mac")
        #expect(admin.phase == .removed(name: "scope mac"))
    }

    /// The real hub behind one that says it knows no scopes, and refuses a decision that names one.
    @Test(.enabled(if: knowsScopes, "this cy knows no scopes")) func scopesBehindAnOlderHub() async throws {
        let box = try #require(realBox)
        let (session, admin) = try await pair(
            "old hub mac", KeyStores.inMemory { (_) async throws(KeyError) in }, box,
            transport: { endpoint in
                let wire = Wire(HubTransports.transport(for: endpoint))
                wire.handle { (request, hub) async throws(TransportError) in
                    if request.path.hasSuffix("/info") {
                        let answer = try await hub.send(request)
                        guard var fields = answer.fields, var features = fields["features"] as? [String: Any] else {
                            return answer
                        }
                        features["scope"] = nil
                        fields["features"] = features
                        return TransportResponse(
                            status: answer.status, headers: answer.headers,
                            body: (try? JSONSerialization.data(withJSONObject: fields)) ?? Data())
                    }
                    let posted = try? ContractJSON.decoder().decode(SignedObject.self, from: request.body)
                    if (posted?.fields["constraints"] as? [String: Any])?["scope"] != nil {
                        return .refusal(400, HubErrorCode(rawValue: "invalid"))
                    }
                    return nil
                }
                return wire
            })
        let job = try await startJob()
        let (grant, flow) = try await jobAsks(job, session)
        #expect(flow.request?.scopes?.choices == [.once] && flow.request?.scopes?.isSent == false)
        #expect(try await approve(flow, grant, of: job).scope == .once)
        #expect(await reported(grant, session)?.scope == .once)
        try await runsOnce(grant, of: job)
        _ = try await cy("grant", "end", job)
        await admin.removeDevice(named: "old hub mac")
        #expect(admin.phase == .removed(name: "old hub mac"))
    }
}

extension TransportResponse {
    fileprivate var fields: [String: Any]? { try? JSONSerialization.jsonObject(with: body) as? [String: Any] }
}
#endif

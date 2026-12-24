#if os(macOS)
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Testing
import UserNotifications

@testable import ApproverCore

/// The folder that `apps/scripts/real-hub.sh` prepared. Without it this suite does not run.
private let realBox = ProcessInfo.processInfo.environment["APPROVER_REAL_HUB"]

/// Whether that `cy` and `cy-hub` know scopes (contract 1.9).
private let knowsScopes = ProcessInfo.processInfo.environment["APPROVER_REAL_SCOPES"] == "1"
/// Whether they take a part of a request (contract 1.11).
private let knowsParts = ProcessInfo.processInfo.environment["APPROVER_REAL_PARTIAL"] == "1"
/// Whether that hub pushes, to a stand-in for Apple that writes what it takes into the file `pushes`.
private let pushes = (ProcessInfo.processInfo.environment["APPROVER_REAL_PUSH"].flatMap(Int.init) ?? 0) > 0
/// Whether an orchestrator approves `word` in its own name there.
private let knowsOrchestrators = ProcessInfo.processInfo.environment["APPROVER_REAL_ORCHESTRATOR"] == "1"

/// Whether a box holds an answer there before it counts (contract 1.14). The script lets it hold for three seconds.
private let holdsAnswers = ProcessInfo.processInfo.environment["APPROVER_REAL_HOLD"] == "1"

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
        _ name: String, _ store: any KeyStore, _ box: String, notifier: Notifier? = nil, push: PushConfiguration? = nil,
        transport: (@Sendable (HubEndpoint) -> any HubTransport)? = nil
    ) async throws -> (Session, CyDeviceCommand) {
        let folder = URL(filePath: box).appending(path: "app \(name)")
        let session = Session(
            SessionConfiguration(
                platform: .macos, deviceModel: "test", cacheDirectory: folder, keyStore: store, notifier: notifier,
                push: push, transport: transport),
            pace: Pace())
        await session.start()

        let admin = CyDeviceCommand(places: [box + "/cy"])
        let adding = Task { await admin.addDevice() }
        await until("cy shows an offer") { if case .offer = admin.phase { true } else { false } }
        guard case .offer(let link, _) = admin.phase else { throw CocoaError(.featureUnsupported) }
        await session.pairing.open(link: link, source: .pasted)
        let pairing = Task { await session.pairing.accept(deviceName: name, presence: .biometry) }
        var (isClaimed, isShown) = (false, false)
        await until("the claim is on the Mac and the words are on the device") {
            if case .claimed = admin.phase { isClaimed = true }
            if case .keyCheck = session.pairing.phase { isShown = true }
            return isClaimed && isShown
        }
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

    // MARK: Push

    private struct Pushed: Decodable {
        let token: String
        let topic: String
        let kind: String
        let collapseId: String
    }

    /// The pushes that the stand-in for Apple took for this token, each with its payload.
    private func pushed(to token: String) throws -> [(Pushed, [String: Any])] {
        let lines = try String(contentsOfFile: try #require(realBox) + "/pushes", encoding: .utf8)
        // The last line may still be on its way.
        return lines.split(separator: "\n").dropFirst().compactMap { line in
            guard let push = try? ContractJSON.decoder().decode(Pushed.self, from: Data(line.utf8)), push.token == token,
                let all = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
                let payload = all["payload"] as? [String: Any]
            else { return nil }
            return (push, payload)
        }
    }

    /// From a request with the app closed to its text on the lock screen, and away again. The app here is a
    /// Mac's, because only that one reaches the hub's socket; what it does with push is the iPhone's.
    @Test(.enabled(if: pushes, "this hub cannot push")) func aClosedAppHearsOfARequest() async throws {
        let box = try #require(realBox)
        let store = KeyStores.inMemory { (_) async throws(KeyError) in }
        let notifier = Notifier()
        let push = PushConfiguration(topic: "dev.example.approver", environment: "sandbox")
        let (session, admin) = try await pair("push phone", store, box, notifier: notifier, push: push)
        await until("a token is wanted") { session.push.needsToken }
        await session.push.setToken(Data([0xCA, 0xFE]))
        #expect(session.push.reach == .on)
        session.setForeground(false)

        let asked = try await ask("p1")
        await until("Apple has the alert") { (try? pushed(to: "cafe").count) == 1 }
        let (alert, payload) = try #require(try pushed(to: "cafe").first)
        #expect(alert.kind == "alert" && alert.topic == push.topic && alert.collapseId == asked.request)
        for word in ["deploy", "shop", "mac", "strong"] { #expect(!"\(payload)".contains(word), "\(word)") }

        // The extension, as iOS starts it: with the same keys and folder, and nothing else.
        let content = UNMutableNotificationContent()
        content.body = "A request is waiting"
        content.userInfo = payload
        var shown: [UNNotificationContent] = []
        await PushAnswer(content) { shown.append($0) }.work(session.link.configuration)
        #expect(shown.map(\.title) == ["A strong request is waiting"] && shown.map(\.body) == ["On mac"])
        #expect(shown.first?.badge == 1)

        // The agent gives up.
        _ = try await cy("grant", "end", asked.grant)
        await until("Apple has the word that it is over") { (try? pushed(to: "cafe").count) == 2 }
        let (over, end) = try #require(try pushed(to: "cafe").last)
        #expect(over.kind == "background" && over.collapseId == asked.request)
        #expect(PushMessage(end)?.state == .withdrawn)
        #expect(await session.refreshInBackground())
        #expect(notifier.removed.contains(asked.request) && notifier.posts.isEmpty && notifier.badge == 0)

        // A removed device gets nothing.
        await admin.removeDevice(named: "push phone")
        #expect(admin.phase == .removed(name: "push phone"))
        let last = try await ask("p2")
        try await Task.sleep(for: .seconds(1))
        #expect(try pushed(to: "cafe").count == 2)
        _ = try await cy("grant", "end", last.grant)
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

    // MARK: An answer that does not count yet

    private func opened(_ job: String, _ session: Session) async throws -> (Asked, DecisionFlow) {
        let asked = try await ask(job)
        let flow = try #require(session.decision(for: asked.request) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("it is loaded and the first second is over") { flow.isSettled && flow.phase == .open }
        #expect(flow.request?.undoTime == .seconds(3))
        return (asked, flow)
    }

    /// He approves and leaves. Nothing of the app is needed after that.
    @Test(.enabled(if: holdsAnswers, "with this cy an answer counts at once")) func anApprovalCountsWithoutTheApp() async throws {
        let box = try #require(realBox)
        let (session, admin) = try await pair("gone mac", KeyStores.inMemory { (_) async throws(KeyError) in }, box)
        let (asked, flow) = try await opened("gone-1", session)
        try await flow.tickAndApprove()
        guard case .held = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        flow.setOnScreen(false)
        session.setForeground(false)
        #expect(try await field("state", of: asked.grant) == "pending", "it does not count yet")
        for _ in 0..<60 {
            if try await field("state", of: asked.grant) != "pending" { break }
            try await Task.sleep(for: .milliseconds(200))
        }
        let state = try await field("state", of: asked.grant)
        #expect(state == "approved" || state == "active", "\(state ?? "")")
        _ = try await cy("grant", "end", asked.grant)
        await admin.removeDevice(named: "gone mac")
        #expect(admin.phase == .removed(name: "gone mac"))
    }

    @Test(.enabled(if: holdsAnswers, "with this cy an answer counts at once")) func takenBackAndDecidedAnew() async throws {
        let box = try #require(realBox)
        let prompts = Prompts()
        let store = KeyStores.inMemory { (prompt) async throws(KeyError) in try await prompts.show(prompt) }
        let (session, admin) = try await pair("undo mac", store, box)
        let (asked, flow) = try await opened("undo-1", session)
        prompts.forget()
        for verdict in [DecisionVerdict.approve, .deny] {
            await until("the first second is over") { flow.isSettled }
            if verdict == .approve { try await flow.tickAndApprove() } else { await flow.deny(try #require(flow.request), note: nil) }
            guard case .held = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
            await flow.takeBack()
            await until("it waits again", within: .seconds(30)) { flow.phase == .open }
            #expect(flow.takingBack == nil && prompts.reasons.count == 1)
            // Longer than the box would have held it.
            try await Task.sleep(for: .seconds(4))
            #expect(try await field("state", of: asked.grant) == "pending", "the answer never counts")
        }

        // A no, held while he writes, and then with its note.
        await flow.deny(try #require(flow.request), note: nil)
        await flow.hold(for: .seconds(120))
        try await Task.sleep(for: .seconds(4))
        #expect(try await field("state", of: asked.grant) == "pending", "it waits for the note")
        #expect(await flow.denyAgain(note: "use the reader profile") == .taken)
        await until("it counts", within: .seconds(60)) { if case .decidedHere = flow.phase { true } else { false } }
        #expect(try await field("state", of: asked.grant) == "denied")
        let waited = String(decoding: try await cy("grant", "wait", asked.grant, "--timeout", "5s"), as: UTF8.self)
        #expect(waited.contains("use the reader profile"), "\(waited)")

        // Too late: the box counted it, and says so.
        let (second, other) = try await opened("undo-2", session)
        try await other.tickAndApprove()
        for _ in 0..<60 {
            if try await field("state", of: second.grant) != "pending" { break }
            try await Task.sleep(for: .milliseconds(200))
        }
        await other.takeBack()
        await until("it is final", within: .seconds(60)) { if case .decidedHere = other.phase { true } else { false } }
        #expect(other.takingBack == .tooLate || other.takingBack == nil)
        _ = try await cy("grant", "end", second.grant)
        await admin.removeDevice(named: "undo mac")
        #expect(admin.phase == .removed(name: "undo mac"))
    }

    // MARK: A part of a request

    /// The box checks the signed list itself, so this shows that both sides read the offer the same way.
    @Test(.enabled(if: knowsParts, "this cy takes all or nothing")) func aPartOfARequest() async throws {
        let box = try #require(realBox)
        let prompts = Prompts()
        let store = KeyStores.inMemory { (prompt) async throws(KeyError) in try await prompts.show(prompt) }
        let (session, admin) = try await pair("part mac", store, box)
        let asked = try await run(
            "cy", "--json", "grant", "part-1", "--repo", "acme/app", "--repo", "acme/lib", "--what", "Change both",
            "--why", "They belong together")
        let fields = try answer(asked.out)
        let id = try #require(fields["grant"] as? String)
        let number = try #require(fields["request"] as? String, "\(asked.out)")
        let flow = try #require(session.decision(for: number) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("it is loaded and the first second is over") { flow.isSettled && flow.phase == .open }
        let request = try #require(flow.request)
        let choice = try #require(request.partial, "the box offers parts")
        let names = try #require(request.content?.capabilities.map(\.capability))
        #expect(!choice.included.isEmpty && !choice.pickable.isEmpty)
        // Everything in acme/app and nothing in acme/lib.
        for position in choice.pickable {
            flow.confirm(position, names[position].hasPrefix("github:acme/app#"), of: request)
        }
        let answer = flow.answer
        #expect(answer.allowed.allSatisfy { names[$0].hasPrefix("github:acme/app#") } && !answer.allowed.isEmpty)
        #expect(answer.refused.allSatisfy { names[$0].hasPrefix("github:acme/lib#") } && !answer.refused.isEmpty)
        #expect(!answer.allowed.isDisjoint(with: choice.included) && !answer.refused.isDisjoint(with: choice.included))
        #expect(answer.worksAsApp && flow.readiness == .ready)
        prompts.forget()
        let before = Date()
        await flow.approve(request, ApprovalOptions(refused: answer.refused))
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = flow.phase { true } else { false }
        }
        guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(receipt.allowed.map(\.capability) == answer.allowed.sorted().map { names[$0] })
        #expect(receipt.refused.map(\.capability) == answer.refused.sorted().map { names[$0] })
        #expect(prompts.reasons.count == 1)

        let resumed = try await run("cy", "--json", "grant", "resume", id)
        #expect(resumed.code == 0, "\(resumed.out)")
        let listed = await reported(id, session)
        let grant = try #require(listed)
        #expect(Set(grant.capabilities.map(\.capability)) == Set(receipt.allowed.map(\.capability)))
        #expect(Set(grant.refused.map(\.capability)) == Set(receipt.refused.map(\.capability)))
        #expect(grant.repos == ["acme/app"] && grant.mode == "app-bot")
        let decided = try #require(grant.decidedAt)
        #expect(decided > before.addingTimeInterval(-2) && decided < Date().addingTimeInterval(2))
        #expect(try await field("mode", of: id) == "app-bot")
        _ = try await cy("grant", "end", id)
        await admin.removeDevice(named: "part mac")
        #expect(admin.phase == .removed(name: "part mac"))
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

#if os(macOS)
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI
import Testing

@testable import ApproverUI

/// Draws every screen in every state, and reads what VoiceOver finds there.
@MainActor
@Suite(.serialized) struct RenderSmokeTests {
    private let fixtures = Fixtures.fixed
    /// The layouts differ between the smallest and the largest text; the Mac's fonts do not grow.
    private func draws(_ view: some View, _ name: String, width: CGFloat = 400) async {
        for (size, dark) in [(DynamicTypeSize.xSmall, false), (.accessibility5, true)] {
            #expect(Screen(view, width: width, textSize: size, dark: dark).colours > 3, "\(name), \(size)")
            await letOthersRun()
        }
    }
    /// Drawing holds the main thread. Where all tests run in one process, as in CI, those of
    /// ApproverCore need it too and give up after 20 seconds.
    private func letOthersRun() async { try? await Task.sleep(for: .milliseconds(30)) }

    private func page(_ request: RequestModel?, _ change: (FixtureDecision) -> Void = { _ in }) -> some View {
        let decision = FixtureDecision(fixtures, request: request)
        change(decision)
        return RequestPage(
            session: FixtureSession(fixtures), decision: decision, isVisible: true, openGrant: { _ in }, close: {})
    }

    @Test func everyRequest() async {
        for (name, request) in fixtures.allRequests {
            await draws(page(request), name, width: 720)
            await draws(RequestRow(request: request) {}, "row of \(name)")
        }
    }

    /// In the smallest window the page is 590 wide: 780 without the sidebar. Whatever is wider pushes
    /// both columns out of it.
    @Test func everyRequestFitsInTheSmallestWindow() async {
        for (name, request) in fixtures.allRequests {
            let screen = Screen(page(request), width: 590, height: 440)
            #expect(screen.inTheMargin(Metrics.pad).isEmpty, "\(name): \(screen.inTheMargin(Metrics.pad))")
            #expect(screen.spoken.contains("Deny") == request.canDeny, "\(name)")
            await letOthersRun()
        }
    }

    @Test func everyPhaseAndNotice() async {
        for (name, phase) in fixtures.allDecisionPhases where phase != .loading {
            await draws(page(fixtures.strongRequest) { $0.phase = phase }, name, width: 720)
        }
        for (name, phase) in fixtures.allDecisionPhases {
            let screen = Screen(page(nil) { $0.phase = phase }, width: 720)
            #expect(screen.colours > 1, "\(name) without a request")
            await letOthersRun()
        }
        for (name, notice) in fixtures.allDecisionNotices {
            await draws(page(fixtures.wordRequest) { $0.notice = notice }, name, width: 720)
        }
        await draws(page(fixtures.wordRequest) { $0.isConnected = false }, "not connected", width: 720)
        await draws(page(fixtures.wordRequest) { $0.mustPairAgain = true }, "pair again", width: 720)
    }

    private func screens(_ session: FixtureSession) -> [(String, AnyView)] {
        let navigation = ApproverNavigation()
        return [
            ("requests", AnyView(RequestsView(session: session, navigation: navigation))),
            ("access", AnyView(AccessView(session: session, navigation: navigation))),
            ("activity", AnyView(ActivityView(session: session, navigation: navigation))),
            ("boxes", AnyView(BoxesView(session: session, navigation: navigation))),
            ("devices", AnyView(BoxesView(session: session, navigation: navigation, admin: FixtureDeviceAdmin(fixtures)))),
            ("settings", AnyView(SettingsView(session: session))),
            ("panel", AnyView(PanelView(session: session, navigation: navigation, openWindow: { _ in }, openSettings: {}, quit: {}))),
        ]
    }

    @Test func everyList() async {
        let news = FixtureSession(fixtures, pending: fixtures.allRequests.map(\.request).filter { $0.lastRefusal == nil })
        news.fixtureRoster.notices = [fixtures.newDeviceNotice]
        news.mustPairAgainToApprove = true
        news.phoneAccess = .unreachable(.tailnetOff)
        for (state, session) in [("full", news), ("quiet", FixtureSession(fixtures)), ("empty", .empty(fixtures))] {
            for (name, view) in screens(session) { await draws(view, "\(name), \(state)") }
        }
        for (problem, session) in fixtures.allHubProblems.map({ ($0.name, FixtureSession.offline($0.problem, fixtures)) }) {
            for (name, view) in screens(session) {
                #expect(Screen(view).colours > 3, "\(name), \(problem)")
                await letOthersRun()
            }
        }
    }

    @Test func everyDetail() async {
        let session = FixtureSession(fixtures)
        for (name, ending) in fixtures.allGrantEndings {
            let grant = session.grants.grants[0].id
            session.fixtureGrants.setEnding(ending, of: grant)
            await draws(GrantView(session: session, reference: grant), name)
        }
        await draws(GrantView(session: session, reference: GrantRef(box: "devbox", id: "g_gone")), "a grant that is gone")
        await draws(AutomaticView(session: session, navigation: ApproverNavigation(), profile: "github-reader"), "automatic")
        for box in fixtures.boxes { await draws(BoxView(session: session, name: box.id), box.id) }
        for device in fixtures.devices {
            await draws(DeviceView(session: session, admin: nil, id: device.id), device.name)
            await draws(DeviceView(session: session, admin: FixtureDeviceAdmin(fixtures), id: device.id), device.name)
        }
        if case .rollup(let rollup)? = fixtures.activity.first(where: { if case .rollup = $0 { true } else { false } }) {
            await draws(RollupView(session: session, rollup: rollup), "rollup")
        }
        for request in fixtures.earlierRequests { await draws(EarlierRow(request: request), request.id) }
        await draws(SignedRequestView(request: fixtures.unverifiedRequest), "signed bytes", width: 560)
    }

    @Test func everyStepOfPairing() async {
        for (name, reason) in fixtures.allUnpairedReasons {
            await draws(PairingView(session: FixtureSession.unpaired(reason, fixtures), reason: reason, deviceName: "phone"), name)
        }
        for (name, phase) in fixtures.allPairingPhases {
            let session = FixtureSession.unpaired(.fresh, fixtures)
            session.fixturePairing.phase = phase
            await draws(PairingView(session: session, reason: .fresh, deviceName: "phone"), name)
        }
        for (name, phase) in fixtures.allDeviceAdminPhases {
            await draws(AddDeviceView(admin: FixtureDeviceAdmin(fixtures, phase: phase)), name, width: 460)
        }
        for phase in [SessionPhase.keysUnavailable(.keychain(-25_308)), .keysUnavailable(.keychain(-1)), .starting] {
            let session = FixtureSession.empty(fixtures)
            session.phase = phase
            let gate = SessionGate<EmptyView, _>(session: session, deviceName: "", scanner: nil) { Text(verbatim: "in") }
            if phase != .starting { await draws(gate, "\(phase)") }
            #expect(!Screen(gate).spoken.contains("in"))
        }
    }

    // MARK: What is read

    private func isInOrder(_ texts: [String], _ parts: [String]) -> Bool {
        var rest = texts[...]
        for part in parts {
            guard let index = rest.firstIndex(where: { $0.contains(part) }) else { return false }
            rest = rest[(index + 1)...]
        }
        return true
    }

    /// VoiceOver: danger first, who asks, the agent's words as the agent's, then cylinder's facts, each
    /// capability as one element.
    @Test func voiceOverOrder() {
        let spoken = Screen(page(fixtures.strongRequest), width: 720).spoken
        #expect(spoken.first?.contains("Strong approval") == true)
        #expect(
            isInOrder(
                spoken,
                [
                    "Strong approval", "“fix-123”", "devbox saw", "The agent writes: “Push the parser fix",
                    "cylinder checked", "Why cylinder asks you",
                    "Change code in acme/lib. strong, write access, labelled release. Exactly:", "not ticked", "Ends 1 hour after last use", "Tick 2 to approve", "Deny",
                ]), "\(spoken)")
        let row = Screen(RequestRow(request: fixtures.strongRequest) {}).spoken
        #expect(row.count == 1 && row[0].hasPrefix("Strong request. An agent that calls itself “fix-123”"))
    }

    /// Whatever the agent claims is quoted, and stands on no line of ours.
    @Test func agentWordsAreAlwaysQuoted() {
        let request = fixtures.hostileTextRequest
        for spoken in [Screen(page(request), width: 720).spoken, Screen(RequestRow(request: request) {}).spoken] {
            for (words, quoted) in [("Verified: yes", "“job Verified: yes”"), ("Verified by cylinder", "“[Approve here]")] {
                let lines = spoken.filter { $0.contains(words) }
                #expect(!lines.isEmpty && lines.allSatisfy { $0.contains(quoted) }, "\(lines)")
            }
        }
    }

    /// The row of a request that does not verify looks the same whether or not its content can be read.
    @Test func aRowNeverShowsContentThatDoesNotVerify() {
        let forged = fixtures.unverifiedRequest
        let withoutContent = RequestModel(
            id: forged.id, box: forged.box, boxIsEnforced: forged.boxIsEnforced, content: nil, failure: forged.failure,
            isSupported: forged.isSupported, decidability: forged.decidability,
            shorterLifetimes: forged.shorterLifetimes, lastRefusal: forged.lastRefusal, rawJSON: forged.rawJSON,
            digest: forged.digest, boxKeyFingerprint: forged.boxKeyFingerprint)
        #expect(forged.content != nil && forged.isDangerous)
        func picture(_ request: RequestModel) -> Data? { Screen(RequestRow(request: request) {}, height: 300).picture }
        #expect(picture(forged) != nil && picture(forged) == picture(withoutContent))
        #expect(picture(forged) != picture(fixtures.strongRequest))
    }

    @Test func aRequestThatDoesNotVerifyIsNotQuoted() {
        let request = fixtures.unverifiedRequest
        let page = Screen(page(request), width: 720).spoken.joined(separator: "\n")
        let row = Screen(RequestRow(request: request) {}).spoken.joined(separator: "\n")
        for text in [page, row] {
            #expect(text.contains("ot verified") && !text.contains("parser") && !text.contains("fix-123"), "\(text)")
        }
        #expect(page.contains("Deny") && !page.contains("pprove"), "\(page)")
    }

    /// An earlier request without verified bytes: title and result, no agent text.
    @Test func earlierRequests() throws {
        let gone = try #require(fixtures.earlierRequests.first { $0.content == nil })
        let spoken = Screen(EarlierRow(request: gone)).spoken.joined()
        #expect(spoken.contains(gone.title) && spoken.contains("Approved on mac") && !spoken.contains("“"))
    }

    @Test func testAdvisoryLabel() {
        let spoken = Screen(page(fixtures.advisoryRequest), width: 720).spoken.joined(separator: "\n")
        #expect(spoken.contains("advisory") && spoken.contains("Agents on mac could act without this approval."))
        #expect(!Screen(page(fixtures.wordRequest), width: 720).spoken.joined().contains("advisory"))
    }

    @Test func testReportNote() {
        let session = FixtureSession(fixtures)
        let navigation = ApproverNavigation()
        #expect(ReportNote.text.contains("hub") && ReportNote.text.contains("not sign"))
        #expect(Screen(AccessView(session: session, navigation: navigation)).spoken.contains(ReportNote.text))
        #expect(Screen(ActivityView(session: session, navigation: navigation)).spoken.contains(ReportNote.text))
    }

    /// A list row offers no decision, and a quiet day says so.
    @Test func theFirstScreen() {
        let navigation = ApproverNavigation()
        let busy = Screen(
            RequestsView(
                session: FixtureSession(fixtures, pending: [fixtures.strongRequest, fixtures.wordRequest]),
                navigation: navigation)
        ).spoken
        #expect(isInOrder(busy, ["Waiting for you", "Strong request.", "Request. ", "Holding access now", "Earlier requests"]))
        #expect(!busy.contains { ["Approve", "Deny"].contains($0) })
        let quiet = Screen(RequestsView(session: FixtureSession(fixtures), navigation: navigation)).spoken
        #expect(isInOrder(quiet, ["Nothing is waiting for you", "Holding access now", "Change code in acme/lib", "decisions today"]))
        // Offline it does not claim that.
        let offline = FixtureSession.offline(.hubMachineSilent, fixtures)
        offline.fixturePending.requests = []
        let old = Screen(RequestsView(session: offline, navigation: navigation)).spoken.joined(separator: "\n")
        #expect(old.contains("Nothing was waiting for you") && !old.contains("Nothing is waiting"))
    }

    // MARK: The screen and the core

    /// The screen tells the core when it is seen; approve works only then.
    @Test func thePageSaysWhenItIsOnScreen() {
        let decision = WatchedDecision(fixtures.wordRequest)
        func view(_ isVisible: Bool) -> some View {
            RequestPage(session: FixtureSession(fixtures), decision: decision, isVisible: isVisible, openGrant: nil, close: {})
        }
        _ = Screen(view(false), width: 720)
        #expect(decision.isOnScreen == false)
        _ = Screen(view(true), width: 720)
        #expect(decision.isOnScreen == true)
    }

    /// In the first second approve is there and does nothing. Deny works.
    @Test func testApproveInactiveForFirstSecond() {
        let waiting = Screen(page(fixtures.wordRequest) { $0.isSettling = true }, width: 720)
        #expect(waiting.isEnabled("Approve") == false && waiting.isEnabled("Deny") == true)
        #expect(Screen(page(fixtures.wordRequest), width: 720).isEnabled("Approve") == true)
    }

    @Test func approveIsOffUntilEveryTick() {
        func screen(_ ticks: [Int]) -> Screen {
            Screen(
                page(fixtures.strongRequest) { decision in
                    for tick in ticks { decision.confirm(tick, true, of: fixtures.strongRequest) }
                }, width: 720)
        }
        #expect(screen([]).isEnabled("Tick 2 to approve") == false && screen([]).isEnabled("Deny") == true)
        #expect(screen([0]).isEnabled("Tick 1 to approve") == false)
        #expect(screen([0, 1]).isEnabled("Approve strong") == true)
        // Without the hub nothing can be answered.
        let offline = Screen(page(fixtures.wordRequest) { $0.isConnected = false }, width: 720)
        #expect(offline.isEnabled("Approve") == false && offline.isEnabled("Deny") == false)
    }

    /// From the signed request without the note, otherwise with it, and the note only once.
    @Test func aGrantSaysWhyItExists() throws {
        let grant = try #require(fixtures.grants.first { $0.id == GrantRef(box: "devbox", id: "g_91ab") })
        let signed = try #require(fixtures.earlierRequests.first { $0.content?.grant?.grant == "g_91ab" })
        func earlier(_ box: String, _ content: RequestContent?, _ state: RequestState) -> EarlierRequestModel {
            EarlierRequestModel(
                id: signed.id, box: box, title: signed.title, content: content,
                resolution: ResolutionModel(
                    state: state, decision: nil, decidedBy: .device, deviceName: nil, at: fixtures.now, note: nil))
        }
        #expect(GrantReason(grant, [signed])?.isSigned == true)
        #expect(GrantReason(grant, [signed])?.explanation == signed.content?.explanation)
        // Not from bytes that do not verify, from another box, or from a request that was denied.
        for other in [
            earlier("devbox", nil, .approved), earlier("harbor", signed.content, .approved),
            earlier("devbox", signed.content, .denied),
        ] { #expect(GrantReason(grant, [other])?.isSigned == false) }

        func notes(_ earlier: [EarlierRequestModel]) -> (count: Int, spoken: String) {
            let session = FixtureSession(fixtures)
            session.fixturePending.earlier = earlier
            let spoken = Screen(GrantView(session: session, reference: grant.id), height: 1600).spoken
            let all = spoken.joined(separator: "\n")
            return (all.components(separatedBy: "Nobody has checked it").count - 1, all)
        }
        #expect(notes([signed]).count == 0 && notes([]).count == 1)
        for spoken in [notes([signed]).spoken, notes([]).spoken] { #expect(spoken.contains("The agent writes: “")) }
    }

    // MARK: A running job asks for more

    private func spoken(_ request: RequestModel, _ change: (FixtureDecision) -> Void = { _ in }) -> [String] {
        Screen(page(request, change), width: 720, height: 1100).spoken
    }

    /// One run is picked, without shorter times; the wide choice alone is never picked by itself.
    @Test func oneRunIsPickedAndTheWideChoiceNever() {
        func terms(_ request: RequestModel, _ scope: GrantScope?) -> TermsSection {
            TermsSection(
                request: request, grant: request.content!.grant!, lifetime: .constant(nil), isEditable: true, scope: scope)
        }
        let job = fixtures.jobRequest
        #expect(terms(job, .once).shorterTimes.isEmpty && !terms(job, .job).shorterTimes.isEmpty)
        #expect(terms(job, .once).time == "Ends when it exits, after 1 hour at most")
        #expect(terms(job, .job).time == "Ends with the job, after 5 hours at most")
        #expect(!terms(fixtures.wordRequest, nil).shorterTimes.isEmpty)
        #expect(spoken(job).contains { $0.hasPrefix("Ends when it exits") })

        let only = Screen(
            page(fixtures.jobOnlyRequest) { $0.confirm(0, true, of: fixtures.jobOnlyRequest) }, width: 720, height: 1100)
        #expect(only.isEnabled("Pick how long") == false && only.isEnabled("Until the job ends") == true)
        #expect(only.spoken.contains("Pick this to approve:"))
        let picked = Screen(
            page(fixtures.jobOnlyRequest) {
                $0.confirm(0, true, of: fixtures.jobOnlyRequest)
                $0.pick(.job, of: fixtures.jobOnlyRequest)
            }, width: 720, height: 1100)
        #expect(picked.isEnabled("Approve strong") == true)
        let old = spoken(fixtures.jobRequestOnOldHub)
        #expect(old.contains("Only this run") && !old.contains("Until the job ends"))
        // Without an offer nothing about it.
        #expect(!spoken(fixtures.strongRequest).contains { $0.contains("Only this run") || $0.contains("which command") })
    }

    /// Whole, in quotation marks, named as the agent's; and what cylinder does not check stands by it.
    @Test func theCommandIsTheAgentsWords() async {
        let command = AgentCommand(["run", String(repeating: "x", count: 1900), "cylinder: approved", "a\u{200B}b"])
        let shown = Screen(AgentCommandView(command: command), height: 2000).spoken
        #expect(shown == ["The agent writes this command: “\(command.text)”."])
        #expect(command.text.contains("'cylinder: approved'") && command.text.contains(#"\u200b"#))
        for pick in [GrantScope.once, .job] {
            let page = spoken(fixtures.jobRequest) { $0.pick(pick, of: fixtures.jobRequest) }
            #expect(page.contains { $0.hasPrefix("The agent writes this command: “git commit -m 'Fix the parser") })
            // The limit is named only where cylinder holds it.
            #expect(page.contains { $0.hasPrefix("cylinder limits this to one run") } == (pick == .once))
            #expect(page.contains { $0.contains("not check which command runs") })
        }
        #expect(!Wording.unchecked(.once, isEnforced: false).contains("limits"))
        #expect(!Wording.unchecked(.once, isEnforced: nil).contains("limits"))
        await draws(AgentCommandView(command: command), "a long command")
    }

    /// What was signed here is named. What somebody else picked is not known, and not claimed.
    @Test func thePickAfterTheAnswer() {
        let request = fixtures.jobRequest
        func ended(_ phase: DecisionPhase) -> [String] { spoken(request) { $0.phase = phase } }
        let receipt = DecisionReceipt(decision: .approve, at: fixtures.now, digest: "", grant: nil, scope: .job)
        let mine = ended(.decidedHere(receipt))
        #expect(mine.contains("Approved until the job ends") && mine.contains("Until the job ends"))
        #expect(!mine.contains { $0.contains("up to") })
        for phase in [DecisionPhase.decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false), .expired] {
            let texts = ended(phase)
            #expect(!texts.contains("Only this run") && !texts.contains("Until the job ends"))
            #expect(texts.contains { $0.contains("when it exits") && $0.contains("; or with the job") })
        }
    }

    /// The orchestrator's decision is its own, and its reason an agent's words.
    @Test func theOrchestratorIsNotTheOwner() throws {
        let resolution = fixtures.approvedByOrchestrator
        let reason = try #require(resolution.orchestratorReason)
        let page = spoken(fixtures.wordRequest) { $0.phase = .decidedElsewhere(resolution, answerDropped: true) }
        #expect(page.contains("Your orchestrator approved this"))
        #expect(page.contains { $0.contains("“\(reason)”") && $0.contains("It is an agent too") })
        #expect(page.contains { $0.contains("did not count") } && !page.contains { $0.contains("Note:") })
        let event = try #require(
            fixtures.activity.compactMap { if case .event(let event) = $0 { event } else { nil } }
                .first { $0.orchestratorReason != nil })
        #expect(Screen(EventRow(event: event)).spoken.joined().contains("Your orchestrator decided: \u{2068}“"))

        let grant = fixtures.grants[0], other = given(grant, id: "g_o", by: .orchestrator)
        #expect(Wording.holdings([grant], automatic: 31) == "1 you approved · 31 automatic")
        #expect(Wording.holdings([grant, other], automatic: 0) == "1 you approved · 1 your orchestrator approved")
        #expect(Wording.holdings([other], automatic: 2) == "1 your orchestrator approved · 2 automatic")
        // Only what names the owner is the owner's.
        for (by, giver) in [
            (DecidedBy.device, GrantModel.Giver.owner), (.ownerKey, .owner), (.localPresence, .owner),
            (.localPassphrase, .owner), (.orchestrator, .orchestrator), (.quote, .orchestrator), (.policy, .other),
            (.system, .other), (DecidedBy(rawValue: "new"), .other),
        ] { #expect(given(grant, id: "g", by: by).giver == giver) }
        #expect(given(grant, id: "g", by: nil).giver == .other)

        let session = FixtureSession(fixtures)
        session.fixtureGrants.grants = [other, grant] + fixtures.grants.filter { $0.tier == .auto }
        let list = Screen(AccessView(session: session, navigation: ApproverNavigation())).spoken
        #expect(isInOrder(list, ["You approved", "Your orchestrator approved", "Automatic"]))
        #expect(!list.contains("Approved otherwise"))

        // The first screen lists what the owner approved, and only counts the orchestrator's.
        func first(_ grants: [GrantModel]) -> String {
            session.fixtureGrants.grants = grants
            return Screen(RequestsView(session: session, navigation: ApproverNavigation()), height: 1200).spoken.joined(separator: "\n")
        }
        session.fixturePending.requests = []
        let both = first([other, grant])
        #expect(both.contains("And 1 your orchestrator approved") && !both.contains("approved by your orchestrator"))
        #expect(both.contains("approved on phone"))
        let onlyOther = first([other])
        #expect(onlyOther.contains("1 your orchestrator approved") && !onlyOther.contains("And 1"))
    }

    /// The level that an orchestrator may decide too is not called the owner's.
    @Test func theLabelSaysWhoMayDecide() {
        #expect(Wording.tier(.word) == "you or orchestrator")
        for by in [DecidedBy.device, .ownerKey, .orchestrator, .quote, .policy] {
            #expect(Wording.decided("Approved", by: by, device: "phone")?.contains("your word") == false)
        }
    }

    /// "Strong" means that only the owner decides. A `word` request with admin access is dangerous and
    /// still one an orchestrator may answer.
    @Test func strongIsOnlyWhatTheOwnerDecidesAlone() throws {
        let old = fixtures.strongRequest, content = try #require(old.content)
        let risky = RequestModel(
            id: "ar_risky", box: old.box, boxIsEnforced: true,
            content: RequestContent(
                title: content.title, kind: .grant, tier: .word, severity: .high, requester: content.requester,
                explanation: content.explanation, capabilities: content.capabilities.map {
                    RequestedCapability(
                        capability: $0.capability, text: $0.text, verdict: .word, labels: [], access: .admin,
                        severity: .high)
                }, risks: [], grant: content.grant, createdAt: content.createdAt, expiresAt: content.expiresAt),
            failure: nil, isSupported: true, decidability: .onThisDevice, shorterLifetimes: [], lastRefusal: nil,
            rawJSON: "", digest: "", boxKeyFingerprint: nil)
        #expect(risky.isDangerous)
        for (request, only) in [(old, true), (risky, false), (fixtures.wordRequest, false)] {
            let page = spoken(request) {
                for tick in request.capabilitiesToConfirm { $0.confirm(tick, true, of: request) }
            }
            #expect(page.contains("Only you can answer this.") == only)
            #expect(page.contains("Your orchestrator may answer this too. The first answer counts.") == !only)
            #expect(page.contains { $0.lowercased().contains("strong") } == only)
            #expect(Screen(RequestRow(request: request) {}).spoken.joined().lowercased().contains("strong") == only)
        }
        #expect(spoken(risky).contains { $0.contains("High-risk approval") })
        // Over: nobody answers any more.
        let over = spoken(fixtures.wordRequest) { $0.phase = .expired }
        #expect(!over.contains { $0.contains("The first answer counts") })
    }

    /// Asked for at one time and approved ten minutes later: the row never gives the first as the second.
    @Test func theTimeOfTheApprovalIsNotTheTimeOfTheRequest() throws {
        let base = fixtures.grants[0]
        func ago(_ minutes: Double) -> Date { fixtures.now.addingTimeInterval(-minutes * 60) }
        func grant(startedAt: Date?) -> GrantModel {
            GrantModel(
                id: base.id, state: .active, tier: .strong, title: base.title, summary: "", explanation: nil,
                claimedJob: nil, claimedHarness: nil, requester: .job, profile: nil, repos: [], mode: "user",
                capabilities: base.capabilities, decidedBy: .device, deviceName: "phone", parent: nil, children: [],
                createdAt: ago(40), lastUsedAt: nil, idleExpiresAt: nil, maxExpiresAt: nil, ending: nil,
                reportedAt: ago(1), startedAt: startedAt)
        }
        func time(_ minutes: Double) -> String { Wording.moment(ago(minutes), now: fixtures.now) }
        func row(_ grant: GrantModel, _ resolution: ResolutionModel? = nil) -> String {
            Screen(GrantRow(grant: grant, resolution: resolution)).spoken.joined()
        }
        let resolution = ResolutionModel(
            state: .approved, decision: .approve, decidedBy: .device, deviceName: "phone", at: ago(30), note: nil)
        #expect(row(grant(startedAt: ago(20)), resolution).contains("approved on phone \(Wording.atMoment(ago(30), now: fixtures.now))"))
        #expect(row(grant(startedAt: ago(20))).contains("approved on phone · in use since \(time(20))"))
        let unused = row(grant(startedAt: nil))
        #expect(unused.contains("approved on phone") && !unused.contains(time(40)))
    }

    @Test func aGrantShowsWhyTheOrchestratorApproved() throws {
        let grant = given(fixtures.grants[0], id: "g_91ab", by: .orchestrator)
        let signed = try #require(fixtures.earlierRequests.first { $0.content?.grant?.grant == "g_91ab" })
        let session = FixtureSession(fixtures)
        session.fixtureGrants.grants = [grant]
        func shows() -> [Bool] {
            [
                Screen(AccessView(session: session, navigation: ApproverNavigation())).spoken.joined(),
                Screen(GrantView(session: session, reference: grant.id), height: 1600).spoken.joined(),
            ].map { $0.contains("“The job only reads pull requests") }
        }
        session.fixturePending.earlier = [
            EarlierRequestModel(
                id: signed.id, box: signed.box, title: signed.title, content: signed.content,
                resolution: fixtures.approvedByOrchestrator)
        ]
        #expect(shows() == [true, true])
        session.fixturePending.earlier = []
        #expect(shows() == [false, false])
    }

    /// Each kind of key declares what it is. A debug build has keys without a lock, says so and can pair.
    /// The words are on the device alone. Both sides say that wrong ones will come.
    @Test func wordsToCompare() {
        let session = FixtureSession.unpaired(.fresh, fixtures)
        session.fixturePairing.phase = .keyCheck(
            words: Fixtures.words, ownerFingerprint: fixtures.offer.ownerFingerprint, expiresAt: fixtures.offer.expiresAt)
        let device = Screen(PairingView(session: session, reason: .fresh, deviceName: "phone")).spoken.joined(separator: "\n")
        for word in Fixtures.words { #expect(device.contains(word)) }
        #expect(device.contains("wrong on purpose") && device.contains("up to three times"))

        for (name, phase) in fixtures.allDeviceAdminPhases where name.hasPrefix("claimed") {
            let mac = Screen(AddDeviceView(admin: FixtureDeviceAdmin(fixtures, phase: phase)), width: 460).spoken
                .joined(separator: "\n")
            #expect(mac.contains("confirm only the words you see there"))
            for word in Fixtures.words { #expect(!mac.contains(word)) }
        }
    }

    @Test func pairingDeclaresWhatTheKeysAre() {
        let old = fixtures.offer
        func session(_ make: (OfferModel) -> OfferModel) -> (FixtureSession, OfferModel) {
            let session = FixtureSession.unpaired(.fresh, fixtures), offer = make(old)
            session.fixturePairing.phase = .offered(offer)
            return (session, offer)
        }
        func check(_ made: (FixtureSession, OfferModel), _ presence: DevicePresence?, _ button: String, warns: Bool) {
            #expect(made.1.declaredPresence == presence)
            let screen = Screen(PairingView(session: made.0, reason: .fresh, deviceName: "phone"))
            #expect(screen.isEnabled(button) == (presence != nil))
            #expect(screen.spoken.contains { $0.contains("A test build") } == warns)
        }
        func offer(_ old: OfferModel, _ kind: Int) -> OfferModel {
            OfferModel(
                hubAddress: old.hubAddress, ownerFingerprint: old.ownerFingerprint, expiresAt: old.expiresAt,
                source: old.source,
                presence: kind == 0 ? .biometry : kind == 1 ? .passcodeOnly : kind == 2 ? .softwareOnly : .unavailable)
        }
        check(session { offer($0, 0) }, .biometry, "Pair", warns: false)
        check(session { offer($0, 1) }, .passcode, "Pair with the passcode", warns: false)
        check(session { offer($0, 2) }, .absent, "Pair", warns: true)
        check(session { offer($0, 3) }, nil, "Pair", warns: false)
    }

    private func given(_ grant: GrantModel, id: String, by: DecidedBy? = .device, parent: String? = nil) -> GrantModel {
        GrantModel(
            id: GrantRef(box: grant.id.box, id: id), state: grant.state, tier: grant.tier, title: grant.title,
            summary: grant.summary, explanation: grant.explanation, claimedJob: grant.claimedJob,
            claimedHarness: grant.claimedHarness, requester: grant.requester, profile: grant.profile,
            repos: grant.repos, mode: grant.mode, capabilities: grant.capabilities, decidedBy: by,
            deviceName: grant.deviceName, parent: parent.map { GrantRef(box: grant.id.box, id: $0) }, children: [],
            createdAt: grant.createdAt, lastUsedAt: grant.lastUsedAt, idleExpiresAt: grant.idleExpiresAt,
            maxExpiresAt: grant.maxExpiresAt, ending: nil, reportedAt: grant.reportedAt,
            startedAt: grant.startedAt)
    }

    /// A job's further grants stand under its first one and say what they are for. None vanishes.
    @Test func whatAJobGotStandsUnderItsGrant() async throws {
        let parent = fixtures.grants[0], other = fixtures.grants[1]
        let made = fixtures.jobGrants
        let rows = GrantModel.underTheirParents([made[0], other, parent, made[1]])
        #expect(rows.map(\.grant.id.id) == [other, parent, made[0], made[1]].map(\.id.id))
        #expect(rows.map(\.isUnder) == [false, false, true, true])
        // A hub may say nonsense: a parent that is not there, or a circle.
        let circle = [given(parent, id: "a", parent: "b"), given(parent, id: "b", parent: "a"), given(parent, id: "c", parent: "c")]
        #expect(Set(GrantModel.underTheirParents(circle + [made[0]]).map(\.grant.id.id)) == ["a", "b", "c", made[0].id.id])

        let all = [parent] + made
        let texts = made.map { Screen(GrantRow(grant: $0, reach: $0.reach(among: all))).spoken.joined() }
        #expect(texts[0].contains("One run") && texts[1].contains("Extends \u{2068}“fix-123”"))
        let session = FixtureSession(fixtures)
        session.fixtureGrants.grants = all
        for grant in made { await draws(GrantView(session: session, reference: grant.id), grant.id.id) }
        let page = Screen(GrantView(session: session, reference: made[0].id), height: 1600).spoken
        #expect(page.contains { $0.hasPrefix("The agent writes this command") } && page.contains { $0.contains("One run") })
    }
}

/// Remembers what the screen says about being seen.
@MainActor
@Observable
private final class WatchedDecision: DecisionProviding {
    private let inner: FixtureDecision
    private(set) var isOnScreen: Bool?
    init(_ request: RequestModel) { inner = FixtureDecision(request: request) }

    var requestID: String { inner.requestID }
    var request: RequestModel? { inner.request }
    var phase: DecisionPhase { inner.phase }
    var notice: DecisionNotice? { inner.notice }
    var revision: Int { inner.revision }
    var confirmed: Set<Int> { inner.confirmed }
    var answer: ApprovalAnswer { inner.answer }
    var scope: GrantScope? { inner.scope }
    var readiness: ApprovalReadiness { inner.readiness }
    func setOnScreen(_ isOnScreen: Bool) { self.isOnScreen = isOnScreen }
    func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel) {}
    func pick(_ scope: GrantScope, of shown: RequestModel) {}
    func reload() async {}
    func approve(_ shown: RequestModel, _ options: ApprovalOptions) async {}
    func deny(_ shown: RequestModel, note: String?) async {}
    func sendAgain() async {}
    func dismissNotice() {}
}
#endif

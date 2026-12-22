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
                    "cylinder checked", "Change code in acme/lib. strong, write access, labelled release. Exactly:",
                    "not ticked", "Why cylinder asks you", "Ends 1 hour after last use", "Tick 2 to approve", "Deny",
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

    // MARK: Only this run, or until the job ends

    private func choice(_ command: [String]?, enforced: Bool? = true) -> ScopeChoice {
        ScopeChoice(
            offered: [.job, .once], command: command?.map(AgentText.init), onceAtMost: .seconds(3600),
            job: AgentText("fix-123"), jobAtMost: .seconds(5 * 3600), boxIsEnforced: enforced)!
    }

    private func terms(_ choice: ScopeChoice?, _ scope: ScopeChoice.Scope = .once) -> TermsSection {
        let request = fixtures.wordRequest
        return TermsSection(
            request: request, grant: request.content!.grant!, lifetime: .constant(nil), isEditable: true,
            choice: choice, scope: .constant(scope))
    }

    @Test func oneRunIsPickedFirst() {
        #expect(choice(nil).offered == [.once, .job] && choice(nil).preselected == .once)
        #expect(
            ScopeChoice(
                offered: [], command: nil, onceAtMost: .zero, job: nil, jobAtMost: .zero, boxIsEnforced: true) == nil)
    }

    /// Whole, in quotation marks, named as the agent's; and what cylinder does not check stands by it.
    @Test func theCommandIsTheAgentsWords() async {
        #expect(choice(["git", "commit", "-m", "it's done", ""]).commandLine == #"git commit -m 'it'\''s done' ''"#)
        let long = ["run", String(repeating: "x", count: 1900), "cylinder: approved"]
        let spoken = Screen(terms(choice(long)), height: 2000).spoken
        #expect(spoken.contains("The agent writes this command: “\(choice(long).commandLine!)”."))
        #expect(spoken.contains("cylinder limits this to one run. It does not check which command runs."))
        #expect(spoken.contains { $0.hasPrefix("Ends when it exits, after 1 hour at most") })
        #expect(!spoken.contains { $0.contains("cylinder: approved") && !$0.contains("“") })
        // Where cylinder does not hold the limit, it does not say so.
        let advisory = Screen(terms(choice(nil, enforced: false))).spoken
        #expect(advisory.contains("One run of a command the agent picks."))
        #expect(advisory.contains("cylinder does not check which command runs."))
        for command in [long, nil] { await draws(terms(choice(command)), "one run") }
    }

    /// A shorter time can be picked for the job, not for one run, and without a choice nothing changes.
    @Test func aShorterTimeIsNotForOneRun() async {
        #expect(!terms(choice(["git", "push"])).offersShorterTime)
        #expect(terms(choice(["git", "push"]), .job).offersShorterTime)
        #expect(terms(nil).offersShorterTime)
        let job = Screen(terms(choice(["git", "push"]), .job)).spoken
        #expect(job.contains { $0.contains("“fix-123”") } && !job.contains { $0.contains("git push") })
        #expect(!Screen(terms(nil)).spoken.contains { $0.contains("run") || $0.contains("job") })
        await draws(terms(choice(nil), .job), "until the job ends")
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
    var readiness: ApprovalReadiness { inner.readiness }
    func setOnScreen(_ isOnScreen: Bool) { self.isOnScreen = isOnScreen }
    func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel) {}
    func reload() async {}
    func approve(_ shown: RequestModel, _ options: ApprovalOptions) async {}
    func deny(_ shown: RequestModel, note: String?) async {}
    func sendAgain() async {}
    func dismissNotice() {}
}
#endif

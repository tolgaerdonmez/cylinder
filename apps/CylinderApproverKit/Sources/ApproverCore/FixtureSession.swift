#if DEBUG
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Observation

/// A session without a hub or keys, for previews and UI tests. Every property can be set, and the
/// actions move it the way the real session would: an answer is held for the request's `undoTime` and
/// ends in `decidedHere`, end in `waitingForBox`. Not in release builds.
@MainActor
@Observable
public final class FixtureSession: SessionProviding {
    public var phase: SessionPhase
    public var connection: Connection = .live
    public var mustPairAgainToApprove = false

    public let fixturePairing: FixturePairing
    public let fixturePending: FixturePending
    public let fixtureGrants: FixtureGrants
    public let fixtureActivity: FixtureActivity
    public let fixtureRoster: FixtureRoster
    public let fixtureNotifications = FixtureNotifications()
    public let fixturePush = FixturePush()
    public let fixturePresence = FixturePresence()
    public var phoneAccess = PhoneAccess.unknown
    public var menuBar: MenuBarState {
        MenuBarState(
            pending: fixturePending.requests.count,
            hasDangerous: fixturePending.requests.contains(where: \.isDangerous))
    }
    public var badge: Int { fixturePending.requests.count(where: \.canDeny) }
    @ObservationIgnored private var decisions: [String: FixtureDecision] = [:]
    @ObservationIgnored private let fixtures: Fixtures

    public var pairing: any PairingProviding { fixturePairing }
    public var pending: any PendingProviding { fixturePending }
    public var grants: any GrantsProviding { fixtureGrants }
    public var activity: any ActivityProviding { fixtureActivity }
    public var roster: any RosterProviding { fixtureRoster }
    public var notifications: any NotificationsProviding { fixtureNotifications }
    public var push: any PushProviding { fixturePush }
    public var presence: any PresenceProviding { fixturePresence }

    /// Paired, live, with full lists and these pending requests.
    public init(_ fixtures: Fixtures = .fixed, pending: [RequestModel] = []) {
        self.fixtures = fixtures
        phase = .paired(fixtures.thisDevice)
        fixturePairing = FixturePairing(fixtures)
        fixturePending = FixturePending(fixtures, requests: pending)
        fixtureGrants = FixtureGrants(fixtures)
        fixtureActivity = FixtureActivity(fixtures)
        fixtureRoster = FixtureRoster(fixtures)
    }

    /// Nothing pending, no grants, no activity.
    public static func empty(_ fixtures: Fixtures = .fixed) -> FixtureSession {
        let session = FixtureSession(fixtures)
        session.fixturePending.lastAskedAt = nil
        session.fixturePending.earlier = []
        session.fixtureGrants.grants = []
        session.fixtureActivity.entries = []
        return session
    }

    public static func unpaired(_ reason: UnpairedReason = .fresh, _ fixtures: Fixtures = .fixed) -> FixtureSession {
        let session = empty(fixtures)
        session.phase = .unpaired(reason)
        session.connection = .connecting
        return session
    }

    /// The hub went away: the lists keep their last content.
    public static func offline(_ problem: HubProblem, _ fixtures: Fixtures = .fixed) -> FixtureSession {
        let session = FixtureSession(fixtures, pending: [fixtures.wordRequest])
        let since = fixtures.now.addingTimeInterval(-38 * 60)
        session.connection = .unavailable(problem, since: since)
        let state = ListState.stale(asOf: since, problem)
        session.fixturePending.state = state
        session.fixtureGrants.state = state
        session.fixtureActivity.state = state
        session.fixtureRoster.state = state
        return session
    }

    public func decision(for requestID: String) -> any DecisionProviding {
        if let known = decisions[requestID] { return known }
        let request = fixturePending.requests.first { $0.id == requestID }
        let decision = FixtureDecision(
            fixtures, requestID: requestID, request: request, phase: request == nil ? .notFound : .open)
        decisions[requestID] = decision
        return decision
    }

    public func start() async {}
    public func setForeground(_ isForeground: Bool) {}
    public func reconnect() async { connection = .live }
    public func open(_ url: URL) async -> LaunchRoute? {
        switch ApproverLink.parse(url) {
        case .request(let id)?: return .request(id: id)
        case .pending?: return .pending
        case .pair(let link)?:
            guard case .unpaired = phase else { return .alreadyPaired }
            await fixturePairing.open(link: link, source: .openedByAnotherProgram)
            return .pairing
        case nil: return nil
        }
    }
    public func refreshInBackground() async -> Bool { true }
    public func backgroundWait() async -> URLRequest? { nil }
    public func forgetPairing() async { phase = .unpaired(.removedByOwner) }
    public func unpair() async { phase = .unpaired(.unpairedHere) }
}

@MainActor
@Observable
public final class FixturePresence: PresenceProviding {
    /// Play the five minutes after a Face ID.
    public var rememberedUntil: Date?
    public var canRemember = true
    public func forget() { rememberedUntil = nil }
}

/// How the box of a `FixtureDecision` plays.
public enum FixtureBox: Sendable {
    case answers
    /// It has not checked in: answers and what is said about them wait at the hub.
    case isAway
    /// The answer counts already when he takes it back or sends his note.
    case isFaster
    /// The hub does not take what is said about an answer.
    case isRefused
}

@MainActor
@Observable
public final class FixtureDecision: DecisionProviding {
    public let requestID: String
    public var request: RequestModel?
    public var phase: DecisionPhase
    public var notice: DecisionNotice?
    public var revision = 0
    public var confirmed: Set<Int> = []
    public var scope: GrantScope?
    /// Play an offline hub or a lost key.
    public var isConnected = true
    public var mustPairAgain = false
    /// Play an answer on its way: with `phase` `working`.
    public var isSending = false
    /// Off by default, so a preview can show the button as it is after the first second.
    public var isSettling = false
    /// Play a prompt that waits: `approve` goes on when this turns false. Off the screen it comes down.
    public var waitsForPresence = false
    @ObservationIgnored private var isTakenDown = false
    /// What the screen asked for, in order.
    public private(set) var approvals: [ApprovalOptions] = []
    public private(set) var denials: [String?] = []
    public private(set) var takeBacks = 0
    public private(set) var holds: [Duration] = []
    public var undoEnds: ContinuousClock.Instant?
    public var takingBack: TakingBack?
    public var box = FixtureBox.answers
    /// Play a hub that takes its time with `takeBack` and `denyAgain`.
    public var isSlow = false
    @ObservationIgnored private var given: ContinuousClock.Instant?
    @ObservationIgnored private var counting: Task<Void, Never>?
    @ObservationIgnored private let fixtures: Fixtures

    public init(
        _ fixtures: Fixtures = .fixed, requestID: String? = nil, request: RequestModel?,
        phase: DecisionPhase = .open, notice: DecisionNotice? = nil
    ) {
        self.fixtures = fixtures
        self.requestID = requestID ?? request?.id ?? "ar_unknown"
        self.request = request
        self.phase = phase
        self.notice = notice
        scope = request?.scopes?.preselected
        confirmed = request?.startingTicks ?? []
    }

    public func reload() async {}

    public var readiness: ApprovalReadiness {
        guard phase == .open, let request, request.canApprove else { return .notPossible }
        if mustPairAgain { return .pairAgain }
        if !isConnected { return .notConnected }
        let missing = request.capabilitiesToConfirm.subtracting(confirmed)
        if !missing.isEmpty { return .unconfirmed(missing) }
        if !request.givesSomething(confirmed) { return .nothingAllowed }
        if request.scopes != nil, scope == nil { return .noScopePicked }
        return isSettling ? .settling : .ready
    }

    public func setOnScreen(_ isOnScreen: Bool) { if !isOnScreen { isTakenDown = true } }

    public func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel) {
        guard phase == .open, shown == request, shown.tickable.contains(capability) else { return }
        let same = shown.partial?.same(as: capability) ?? [capability]
        if isConfirmed { confirmed.formUnion(same) } else { confirmed.subtract(same) }
    }

    public var answer: ApprovalAnswer {
        request?.answer(with: confirmed)
            ?? ApprovalAnswer(allowed: [], refused: [], ticked: 0, tickable: 0, worksAsApp: false)
    }

    public func pick(_ scope: GrantScope, of shown: RequestModel) {
        guard phase == .open, shown == request, shown.scopes?.choices.contains(scope) ?? false else { return }
        self.scope = scope
    }

    public func approve(_ shown: RequestModel, _ options: ApprovalOptions) async {
        guard readiness == .ready, shown == request, shown.allows(options, picked: scope, ticks: confirmed) else { return }
        if waitsForPresence {
            (phase, isTakenDown) = (.working(.approve), false)
            while waitsForPresence, !isTakenDown { try? await Task.sleep(for: .milliseconds(5)) }
            guard phase == .working(.approve) else { return }
            phase = .open
            if isTakenDown { return notice = .presenceCancelled }
        }
        approvals.append(options)
        let receipt = fixtures.approvedReceipt
        give(
            DecisionReceipt(
                decision: receipt.decision, at: receipt.at, digest: receipt.digest, grant: receipt.grant, scope: scope,
                allowed: part(of: shown, answer.allowed), refused: part(of: shown, answer.refused)))
    }

    /// It counts when its time is over, as at a box.
    private func give(_ receipt: DecisionReceipt) {
        takingBack = nil
        guard let time = request?.undoTime else { return phase = .decidedHere(receipt) }
        given = .now
        phase = box == .isAway ? .waitingForBox(receipt, boxLastSeen: fixtures.now) : .held(receipt)
        counts(receipt, after: time)
    }

    private func counts(_ receipt: DecisionReceipt, after time: Duration) {
        guard let given else { return }
        undoEnds = given + time
        counting?.cancel()
        counting = Task { [weak self] in
            try? await Task.sleep(until: given + time)
            guard !Task.isCancelled, let self, case .held = phase else { return }
            count()
        }
    }

    private var receipt: DecisionReceipt? {
        switch phase {
        case .held(let receipt), .waitingForBox(let receipt, _): receipt
        default: nil
        }
    }

    /// The box says that the answer counts now.
    public func count() {
        guard let receipt else { return }
        counting?.cancel()
        let isTooLate = takingBack != nil
        (phase, undoEnds) = (.decidedHere(receipt), nil)
        takingBack = isTooLate ? .tooLate : nil
    }

    /// The box says that it took the answer back.
    public func waitAgain() {
        counting?.cancel()
        (phase, undoEnds, takingBack) = (.open, nil, nil)
    }

    private func hubAnswers() async { while isSlow { try? await Task.sleep(for: .milliseconds(5)) } }

    public func takeBack() async {
        guard receipt != nil, undoEnds != nil else { return }
        takeBacks += 1
        takingBack = .sending
        await hubAnswers()
        guard takingBack == .sending else { return }
        switch box {
        case .answers: waitAgain()
        case .isAway: takingBack = .waitingForBox
        case .isFaster: count()
        case .isRefused: takingBack = .failed
        }
    }

    public func hold(for duration: Duration) async {
        holds.append(duration)
        guard box != .isRefused, let receipt, receipt.decision == .deny else { return }
        counts(receipt, after: duration)
    }

    public func denyAgain(note: String?) async -> SecondDenial {
        await hubAnswers()
        guard let receipt, box != .isFaster else {
            count()
            return .tooLate
        }
        guard box != .isRefused else { return .failed }
        denials.append(note)
        give(receipt)
        return .taken
    }

    private func part(of shown: RequestModel, _ positions: Set<Int>) -> [RequestedCapability] {
        positions.sorted().compactMap { shown.content?.capabilities[$0] }
    }

    public func deny(_ shown: RequestModel, note: String?) async {
        guard phase == .open, shown == request, shown.canDeny else { return }
        denials.append(note)
        give(fixtures.deniedReceipt)
    }

    public func sendAgain() async {
        guard case .notDelivered(let verdict, _) = phase else { return }
        give(verdict == .approve ? fixtures.approvedReceipt : fixtures.deniedReceipt)
    }

    public func dismissNotice() { notice = nil }
}

@MainActor
@Observable
public final class FixturePending: PendingProviding {
    public var state: ListState
    public var requests: [RequestModel]
    public var lastAskedAt: Date?
    public var earlier: [EarlierRequestModel]

    init(_ fixtures: Fixtures, requests: [RequestModel]) {
        earlier = fixtures.earlierRequests
        state = .loaded(asOf: fixtures.now)
        self.requests = requests
        lastAskedAt = fixtures.now.addingTimeInterval(-25 * 60)
    }

    public var postponed: [String] = []
    public var queue: [RequestModel] {
        let mine = requests.filter(\.canDeny)
        return mine.filter { !postponed.contains($0.id) }
            + postponed.compactMap { id in mine.first { $0.id == id } }
    }
    public func postpone(_ requestID: String) {
        bringBack(requestID)
        postponed.append(requestID)
    }
    public func bringBack(_ requestID: String) { postponed.removeAll { $0 == requestID } }

    public func refresh() async {}
}

@MainActor
@Observable
public final class FixtureGrants: GrantsProviding {
    public var state: ListState
    public var grants: [GrantModel]
    public var counts: TierCounts {
        TierCounts(
            auto: grants.count { $0.tier == .auto }, word: grants.count { $0.tier == .word },
            strong: grants.count { $0.tier == .strong })
    }

    init(_ fixtures: Fixtures) {
        state = .loaded(asOf: fixtures.now)
        grants = fixtures.grants
    }

    public func refresh() async {}

    public func end(_ grant: GrantRef) async { setEnding(.waitingForBox(lastSeen: nil), of: grant) }

    public func setEnding(_ ending: GrantEnding?, of grant: GrantRef) {
        grants = grants.map { $0.id == grant ? $0.with(ending: ending) : $0 }
    }
}

extension GrantModel {
    /// A copy with another ending, for fixtures.
    public func with(ending: GrantEnding?) -> GrantModel {
        GrantModel(
            id: id, state: state, tier: tier, title: title, summary: summary, explanation: explanation,
            claimedJob: claimedJob, claimedHarness: claimedHarness, requester: requester, profile: profile,
            repos: repos, mode: mode, capabilities: capabilities, decidedBy: decidedBy, deviceName: deviceName,
            parent: parent, children: children, createdAt: createdAt, lastUsedAt: lastUsedAt,
            idleExpiresAt: idleExpiresAt, maxExpiresAt: maxExpiresAt, ending: ending, reportedAt: reportedAt,
            scope: scope, command: command, startedAt: startedAt,
            decidedAt: decidedAt, refused: refused)
    }
}

@MainActor
@Observable
public final class FixtureActivity: ActivityProviding {
    public var state: ListState
    public var filter: ActivityFilter = .notable
    public var box: String?
    public var entries: [ActivityEntry]
    public var hasMore = false
    public var days: [DayStats]
    @ObservationIgnored private let fixtures: Fixtures

    init(_ fixtures: Fixtures) {
        self.fixtures = fixtures
        state = .loaded(asOf: fixtures.now)
        entries = fixtures.activity
        days = fixtures.days
    }

    public func show(_ filter: ActivityFilter, box: String?) async {
        self.filter = filter
        self.box = box
        entries =
            switch filter {
            case .notable: fixtures.activity
            case .attention:
                fixtures.activity.filter {
                    if case .event(let event) = $0 { event.level == .attention } else { false }
                }
            case .everything:
                fixtures.activity.flatMap { entry in
                    if case .rollup = entry { fixtures.rollupEvents.map(ActivityEntry.event) } else { [entry] }
                }
            }
        if let box {
            entries = entries.filter {
                switch $0 {
                case .event(let event): event.box == box
                case .rollup(let rollup): rollup.box == box
                }
            }
        }
    }

    public func refresh() async {}
    public func loadMore() async {}
    public func events(in rollup: ActivityRollupModel) async throws(HubProblem) -> [ActivityEventModel] {
        fixtures.rollupEvents
    }
}

@MainActor
@Observable
public final class FixtureRoster: RosterProviding {
    public var state: ListState
    public var boxes: [BoxModel]
    public var devices: [DeviceModel]
    public var notices: [DeviceNotice] = []

    init(_ fixtures: Fixtures) {
        state = .loaded(asOf: fixtures.now)
        boxes = fixtures.boxes
        devices = fixtures.devices
    }

    public func refresh() async {}
    public func dismiss(_ notice: DeviceNotice) { notices.removeAll { $0 == notice } }
}

@MainActor
@Observable
public final class FixtureNotifications: NotificationsProviding {
    public var showsDetails = false
    public var isAllowed: Bool? = true
    public func refreshPermission() async {}
}

@MainActor
@Observable
public final class FixturePush: PushProviding {
    public var reach = PushReach.off(.hub)
    public var needsToken = false
    public func setToken(_ token: Data) async {}
    public func tokenFailed() {}
}

@MainActor
@Observable
public final class FixturePairing: PairingProviding {
    public var phase: PairingPhase = .idle
    @ObservationIgnored private let fixtures: Fixtures

    public init(_ fixtures: Fixtures = .fixed, phase: PairingPhase = .idle) {
        self.fixtures = fixtures
        self.phase = phase
    }

    public func open(link: String, source: PairingLinkSource) async { phase = .offered(fixtures.offer) }
    public func accept(deviceName: String, presence: DevicePresence) async {
        phase = .keyCheck(
            words: Fixtures.words, ownerFingerprint: fixtures.offer.ownerFingerprint,
            expiresAt: fixtures.offer.expiresAt)
    }
    public func cancel() async { phase = .idle }
}

@MainActor
@Observable
public final class FixtureDeviceAdmin: DeviceAdminProviding {
    public var phase: DeviceAdminPhase
    public var cyPath: String? = "/usr/local/bin/cy"
    @ObservationIgnored private let fixtures: Fixtures

    public init(_ fixtures: Fixtures = .fixed, phase: DeviceAdminPhase = .idle) {
        self.fixtures = fixtures
        self.phase = phase
    }

    public func addDevice() async {
        phase = fixtures.allDeviceAdminPhases.first { $0.name == "offer" }?.phase ?? .starting
    }
    public func cancel() async { phase = .rejected(reason: "declined") }
    public func removeDevice(named name: String) async { phase = .removed(name: name) }
    public func reset() { phase = .idle }
}
#endif

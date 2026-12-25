// The interface of ApproverCore: what the screens read and the actions they call.
//
// The models hold facts, not layout: no order, grouping, navigation or wording for the owner,
// except text that cylinder, a box or an agent wrote. A screen decides all of that. The stores
// are protocols, so screens and previews run on `FixtureSession` and the apps on the real one.
//
// Every value of type `AgentText` was written by an agent. Show it with `Text(verbatim:)` and
// marked as the agent's words. Ask the owner of the ApproverCore step before you change a
// declaration.
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Observation

// MARK: - A request

/// The agent's own words: what it wants to do, and why it needs this access.
public struct AgentExplanation: Hashable, Sendable {
    public let what: AgentText
    public let why: AgentText
    public init(what: AgentText, why: AgentText) {
        self.what = what
        self.why = why
    }

    public init(_ explanation: Explanation) {
        what = AgentText(explanation.what)
        why = AgentText(explanation.why)
    }
}

public struct RequesterModel: Hashable, Sendable {
    public let role: RequesterRole
    /// What the box itself saw. `nil`: the box could observe nothing it trusts.
    public let observed: ObservedRequester?
    /// Claimed by the agent.
    public let claimedJob: AgentText?
    /// Claimed by the agent.
    public let claimedHarness: AgentText?
    /// Set when a job asks for more than it has.
    public let parentGrant: String?
    public init(
        role: RequesterRole, observed: ObservedRequester?, claimedJob: AgentText?, claimedHarness: AgentText?,
        parentGrant: String?
    ) {
        self.role = role
        self.observed = observed
        self.claimedJob = claimedJob
        self.claimedHarness = claimedHarness
        self.parentGrant = parentGrant
    }
}

/// A line of cylinder's risk assessment.
public struct RiskModel: Hashable, Sendable, Identifiable {
    /// Its position in the signed body.
    public let id: Int
    public let level: RiskLevel
    public let text: String
    public init(id: Int, level: RiskLevel, text: String) {
        self.id = id
        self.level = level
        self.text = text
    }
}

public enum Decidability: Hashable, Sendable {
    case onThisDevice
    /// This device's tiers do not cover it. The names are the roster's devices that can.
    case elsewhere(devices: [String])
}

/// The signed part of a request, parsed. All of it comes from the signed body.
public struct RequestContent: Hashable, Sendable {
    /// Written by cylinder.
    public let title: String
    public let kind: RequestKind
    public let tier: Tier
    public let severity: Severity
    public let requester: RequesterModel
    public let explanation: AgentExplanation
    public let capabilities: [RequestedCapability]
    public let risks: [RiskModel]
    /// `nil` for a kind this app does not know.
    public let grant: GrantSubject?
    public let createdAt: Date
    public let expiresAt: Date
    public init(
        title: String, kind: RequestKind, tier: Tier, severity: Severity, requester: RequesterModel,
        explanation: AgentExplanation, capabilities: [RequestedCapability], risks: [RiskModel],
        grant: GrantSubject?, createdAt: Date, expiresAt: Date
    ) {
        self.title = title
        self.kind = kind
        self.tier = tier
        self.severity = severity
        self.requester = requester
        self.explanation = explanation
        self.capabilities = capabilities
        self.risks = risks
        self.grant = grant
        self.createdAt = createdAt
        self.expiresAt = expiresAt
    }
}

extension RequestContent {
    /// The command a job says it needs the access for. The agent's words: nobody checks what runs.
    public var command: AgentCommand? { grant?.command.map(AgentCommand.init) }
}

/// What the owner may pick for a request of a running job (contract 1.9).
public struct ScopeOffer: Hashable, Sendable {
    /// In the order to show them, never empty. Only scopes this app knows.
    public let choices: [GrantScope]
    /// With `once` the grant ends with its run, after this time at the latest.
    public let onceLimit: Duration
    /// With `job` it ends with the job's grant, after this time at the latest.
    public let jobLimit: Duration
    /// `false`: the hub is too old to carry a pick, so `once` is the only choice, and the decision
    /// goes without a scope. The box takes that as one run.
    public let isSent: Bool
    public init(choices: [GrantScope], onceLimit: Duration, jobLimit: Duration, isSent: Bool = true) {
        self.choices = choices
        self.onceLimit = onceLimit
        self.jobLimit = jobLimit
        self.isSent = isSent
    }

    /// `once` when it is a choice, else nothing: the owner has to pick the wide one himself.
    public var preselected: GrantScope? { choices.contains(.once) ? .once : nil }
}

/// Everything a screen can say about a request.
public struct RequestModel: Hashable, Sendable, Identifiable {
    public let id: String
    public let box: String
    /// `false`: agents on this box could act without this approval. `nil` when the box is not in
    /// the roster.
    public let boxIsEnforced: Bool?
    /// `nil` when the signed body could not be read. The request can then only be denied.
    public let content: RequestContent?
    /// `nil`: verified.
    public let failure: VerificationFailure?
    /// `false`: a kind or version this app does not know. "Update the app to decide this."
    public let isSupported: Bool
    public let decidability: Decidability
    /// The lifetimes to offer instead of the full one, 5 minutes to the request's maximum. Ask
    /// `lifetimes(for:)`: one run has none.
    public let shorterLifetimes: [Duration]
    /// Set when a box refused an earlier decision and the request can be decided again.
    public let lastRefusal: BoxRefusal?

    /// The signed bytes as readable JSON, unknown fields included.
    public let rawJSON: String
    public let digest: String
    public let boxKeyFingerprint: String?
    /// `nil`: the request offers no scopes. Then there is nothing to pick.
    public let scopes: ScopeOffer?
    /// What can be allowed or refused by itself, from the verified bytes. `nil`: a yes is for
    /// everything, because the box or the hub takes no other.
    public let partial: PartialChoice?
    /// How long an answer given here can be taken back, from the verified bytes (contract 1.14). `nil`: it
    /// counts at once, or the hub is too old to pass a take-back on. Then offer neither that nor a note after
    /// a denial.
    public internal(set) var undoTime: Duration?

    public init(
        id: String, box: String, boxIsEnforced: Bool?, content: RequestContent?, failure: VerificationFailure?,
        isSupported: Bool, decidability: Decidability, shorterLifetimes: [Duration], lastRefusal: BoxRefusal?,
        rawJSON: String, digest: String, boxKeyFingerprint: String?, scopes: ScopeOffer? = nil,
        partial: PartialChoice? = nil, undoTime: Duration? = nil
    ) {
        self.id = id
        self.box = box
        self.boxIsEnforced = boxIsEnforced
        self.content = content
        self.failure = failure
        self.isSupported = isSupported
        self.decidability = decidability
        self.shorterLifetimes = shorterLifetimes
        self.lastRefusal = lastRefusal
        self.rawJSON = rawJSON
        self.digest = digest
        self.boxKeyFingerprint = boxKeyFingerprint
        self.scopes = scopes
        self.partial = partial
        self.undoTime = undoTime
    }

    /// The lifetimes to offer with the scope that is picked, `DecisionProviding.scope`.
    public func lifetimes(for scope: GrantScope?) -> [Duration] {
        scope == .once || scope == nil && scopes != nil ? [] : shorterLifetimes
    }

    /// From signed fields only: tier `strong` or severity `high`. An unreadable request counts.
    public var isDangerous: Bool {
        guard let content else { return true }
        return content.tier == .strong || content.severity == .high
    }

    /// Whether approve may be offered at all. `DecisionProviding.readiness` says whether it works
    /// now. A request that names no capability cannot be approved: nothing would say what it allows.
    public var canApprove: Bool {
        guard let content else { return false }
        return failure == nil && isSupported && decidability == .onThisDevice && !content.capabilities.isEmpty
    }

    public var canDeny: Bool { decidability == .onThisDevice }

    /// The capabilities the owner has to tick before approve when he can only take everything, as
    /// positions in `content.capabilities`: on a dangerous request every one that is not automatic,
    /// or all of them when none needs him by itself. Empty for any other request, and when he can
    /// allow a part (`partial`).
    public var capabilitiesToConfirm: Set<Int> {
        guard partial == nil, isDangerous, let capabilities = content?.capabilities else { return [] }
        let asked = capabilities.indices.filter { capabilities[$0].verdict != .auto }
        return Set(asked.isEmpty ? Array(capabilities.indices) : asked)
    }

    /// Everything with a tick, as positions. With `partial` a missing tick means refused, without it
    /// that approve waits.
    public var tickable: Set<Int> { partial?.pickable ?? capabilitiesToConfirm }

    /// The ticks a request starts with: with `partial` all of them, on a dangerous request only what
    /// is automatic. Without `partial` none.
    public var startingTicks: Set<Int> {
        guard let partial else { return [] }
        return isDangerous ? partial.pickable.filter { isAutomatic($0) } : partial.pickable
    }

    /// What a yes with these ticks says.
    public func answer(with ticks: Set<Int>) -> ApprovalAnswer {
        let all = Set((content?.capabilities ?? []).indices)
        guard let partial else {
            return ApprovalAnswer(allowed: all, refused: [], ticked: all.count, tickable: all.count, worksAsApp: false)
        }
        /// A capability that is listed twice counts once.
        func count(_ positions: Set<Int>) -> Int { Set(positions.map { partial.same(as: $0) }).count }
        let allowed = partial.allowed(by: ticks)
        return ApprovalAnswer(
            allowed: allowed, refused: partial.refused(by: ticks),
            ticked: count(allowed.intersection(partial.pickable)), tickable: count(partial.pickable),
            worksAsApp: partial.worksAsApp(with: ticks))
    }

    /// Whether these ticks give the agent something it does not get by itself. A yes to nothing is a no.
    func givesSomething(_ ticks: Set<Int>) -> Bool {
        guard let partial else { return true }
        let asked = partial.pickable.filter { !isAutomatic($0) }
        return !ticks.isDisjoint(with: asked.isEmpty ? partial.pickable : asked)
    }

    private func isAutomatic(_ position: Int) -> Bool { content?.capabilities[position].verdict == .auto }
}

// MARK: - Deciding

/// How a request ended, or who was first.
public struct ResolutionModel: Hashable, Sendable {
    public let state: RequestState
    /// `nil` when nobody decided.
    public let decision: DecisionVerdict?
    public let decidedBy: DecidedBy
    public let deviceName: String?
    public let at: Date
    /// The owner's note.
    public let note: String?
    /// Why an orchestrator decided this by itself: `decidedBy` is `orchestrator`. An agent's words,
    /// and nothing the owner said.
    public let orchestratorReason: AgentText?
    /// `note` as the hub reports it. It goes to where it belongs by `decidedBy`.
    public init(
        state: RequestState, decision: DecisionVerdict?, decidedBy: DecidedBy, deviceName: String?, at: Date,
        note: String?
    ) {
        self.state = state
        self.decision = decision
        self.decidedBy = decidedBy
        self.deviceName = deviceName
        self.at = at
        let isOrchestrators = decidedBy == .orchestrator
        self.note = isOrchestrators ? nil : note
        orchestratorReason = isOrchestrators ? note.map(AgentText.init) : nil
    }
}

/// What a yes says, as positions in `content.capabilities`. The screen shows this, and what is signed is
/// the same.
public struct ApprovalAnswer: Hashable, Sendable {
    /// The ticked ones, and those that come along with them (`PartialChoice.included`).
    public let allowed: Set<Int>
    /// Hand these back in `ApprovalOptions.refused`.
    public let refused: Set<Int>
    /// For "Allow 1 of 2".
    public let ticked: Int
    public let tickable: Int
    /// Pushes and pull requests of the agent will appear under the name of the box's App and not the
    /// owner's. Say so next to the ticks.
    public let worksAsApp: Bool
    public init(allowed: Set<Int>, refused: Set<Int>, ticked: Int, tickable: Int, worksAsApp: Bool) {
        self.allowed = allowed
        self.refused = refused
        self.ticked = ticked
        self.tickable = tickable
        self.worksAsApp = worksAsApp
    }
}

/// The decision this device signed.
public struct DecisionReceipt: Hashable, Sendable {
    public let decision: DecisionVerdict
    public let at: Date
    /// SHA-256 of the signed decision, for comparing with the audit log.
    public let digest: String
    /// The grant an approval made or activated.
    public let grant: GrantRef?
    /// What a job's request was approved for. `nil` for any other decision.
    public let scope: GrantScope?
    /// What the signed decision allows. Empty for a denial.
    public let allowed: [RequestedCapability]
    /// What an approval left out. Empty when it allows everything, and for a denial.
    public let refused: [RequestedCapability]
    /// The denial counted before the note that was sent after it reached the box, so the agent has no note.
    public let noteIsLost: Bool
    public init(
        decision: DecisionVerdict, at: Date, digest: String, grant: GrantRef?, scope: GrantScope? = nil,
        allowed: [RequestedCapability] = [], refused: [RequestedCapability] = [], noteIsLost: Bool = false
    ) {
        self.decision = decision
        self.at = at
        self.digest = digest
        self.grant = grant
        self.scope = scope
        self.allowed = allowed
        self.refused = refused
        self.noteIsLost = noteIsLost
    }
}

/// Where a request on screen stands. Each case has its own thing to say (design.md, "States").
public enum DecisionPhase: Hashable, Sendable {
    case loading
    /// It can be decided, as far as `RequestModel.canApprove` and `canDeny` allow.
    case open
    /// The presence prompt is up, or the answer is on its way.
    case working(DecisionVerdict)
    /// Signed and not delivered. `sendAgain` sends the same signature, without a prompt.
    case notDelivered(DecisionVerdict, HubProblem)
    /// Decided here and confirmed by the box. The signature of this device was found again in the
    /// hub's answer; a hub that only says "this was you" gets `decidedElsewhere`.
    case decidedHere(DecisionReceipt)
    /// Sent. The box has not confirmed yet.
    case waitingForBox(DecisionReceipt, boxLastSeen: Date?)
    /// The box has it, and it does not count yet: until its time is over it can be taken back.
    case held(DecisionReceipt)
    /// Someone else decided. `answerDropped`: this device had answered too, and that answer did
    /// not count.
    case decidedElsewhere(ResolutionModel, answerDropped: Bool)
    /// The box refused this device's decision and the request is over.
    case refusedByBox(BoxRefusal)
    /// Nothing was granted.
    case expired
    /// The requester gave up. Nothing was granted.
    case withdrawn
    /// The hub knows no such request.
    case notFound
    /// Could not be loaded.
    case unavailable(HubProblem)
}

/// Where taking an answer back stands. That it is taken back is not among these: only the box says so, and
/// then `DecisionPhase` is `open` again.
public enum TakingBack: Hashable, Sendable {
    case sending
    /// The hub has it. It counts when the box next asks, together with the answer.
    case waitingForBox
    /// The answer was final before.
    case tooLate
    /// The hub was not reached, or the hub or the box refused it. `phase` says where the answer stands.
    case failed
}

/// What became of a denial that was sent once more with its note.
public enum SecondDenial: Hashable, Sendable {
    /// It has taken the place of the first, and its time starts anew.
    case taken
    /// The first one was final before, and stands without the note.
    case tooLate
    /// It did not get there. The first one stands without the note.
    case failed
}

/// Something to say once above an open request.
public enum DecisionNotice: Hashable, Sendable {
    /// The request was reloaded because it is not the one that was on screen. Everything the
    /// owner had acknowledged or entered is void.
    case changed
    case presenceCancelled
    case presenceFailed
    /// The enrolled biometry changed: this device can read and deny, and must pair again to
    /// approve.
    case biometryChanged
    /// The hub refused this answer, for a reason without its own phase.
    case refused(HubRefusal)
}

/// What the owner may add to an approval.
public struct ApprovalOptions: Hashable, Sendable {
    /// One of `RequestModel.lifetimes(for: scope)`, `nil` for the full lifetime.
    public var lifetime: Duration?
    /// One line of at most 200 characters. The agent reads it.
    public var note: String?
    /// `DecisionProviding.scope` as it is on screen. Another value approves nothing. `nil` on a
    /// request that offers scopes means `once`.
    public var scope: GrantScope?
    /// `DecisionProviding.answer.refused` as it is on screen. Another value approves nothing, so a
    /// screen that does not show what is refused can only approve everything.
    public var refused: Set<Int>
    public init(
        lifetime: Duration? = nil, note: String? = nil, scope: GrantScope? = nil, refused: Set<Int> = []
    ) {
        self.lifetime = lifetime
        self.note = note
        self.scope = scope
        self.refused = refused
    }
}

/// Whether `approve` does something now, and if not, what is missing.
public enum ApprovalReadiness: Hashable, Sendable {
    case ready
    /// The request is not `open`, or `RequestModel.canApprove` is false.
    case notPossible
    /// The decide key is gone.
    case pairAgain
    /// The hub is not reachable.
    case notConnected
    /// These capabilities are not ticked yet.
    case unconfirmed(Set<Int>)
    /// The request offers no `once`, and the owner has not picked what it does offer.
    case noScopePicked
    /// Of a request that can be approved in part nothing is ticked, or only what the owner's rules
    /// allow anyway. Offer deny.
    case nothingAllowed
    /// Not on screen, or in the first second there. It starts again when the request or the picked
    /// scope changes.
    case settling
}

/// One request on screen, followed live. The only place that can approve.
///
/// Every action takes the `RequestModel` that is on screen. When that is no longer the request
/// held here, nothing is signed and `notice` is `changed`: what was shown is what is signed.
@MainActor
public protocol DecisionProviding: AnyObject, Observable {
    var requestID: String { get }
    /// `nil` while loading, and when it could not be loaded.
    var request: RequestModel? { get }
    var phase: DecisionPhase { get }
    var notice: DecisionNotice? { get }
    /// Rises when other bytes than before are shown. Go to the top and empty the note then; the
    /// ticks are cleared here.
    var revision: Int { get }
    /// The capabilities that are ticked, as positions in `content.capabilities`. They start as
    /// `RequestModel.startingTicks`, and start again when the request changes.
    var confirmed: Set<Int> { get }
    /// What a yes with these ticks says now. Show what it refuses.
    var answer: ApprovalAnswer { get }
    /// The scope picked for a job's request, at first `RequestModel.scopes.preselected`. `nil` when
    /// the request offers none, or while nothing is picked.
    var scope: GrantScope? { get }
    /// For the approve button.
    var readiness: ApprovalReadiness { get }
    /// While `phase` is `working`: signed, so nobody is asked for anything any more, and on its way.
    var isSending: Bool { get }
    /// Until when the answer given here can be taken back: `RequestModel.undoTime` from the moment it was
    /// given, and never longer than the box holds it. `nil`: there is none, or it is final.
    var undoEnds: ContinuousClock.Instant? { get }
    /// Set by `takeBack`, until the request is open again or another answer is given.
    var takingBack: TakingBack? { get }

    /// Call it with `true` when the request appears and `false` when it goes. Approve works only
    /// in between, and leaving takes a presence prompt down.
    func setOnScreen(_ isOnScreen: Bool)
    /// Ticks or unticks one of `shown.tickable`.
    func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel)
    /// Picks one of `shown.scopes.choices`. Another pick than before makes approve wait a second
    /// again.
    func pick(_ scope: GrantScope, of shown: RequestModel)
    func reload() async
    /// Shows the presence prompt once, unless `SessionProviding.presence` says that it will not, then
    /// signs and sends. Does nothing unless `readiness` is `ready` and the options are allowed.
    func approve(_ shown: RequestModel, _ options: ApprovalOptions) async
    /// No prompt.
    func deny(_ shown: RequestModel, note: String?) async
    /// After `notDelivered`: the identical signed decision again.
    func sendAgain() async
    /// Asks the box to forget the answer given here. No prompt. Returns when the hub has answered;
    /// `phase` and `takingBack` say what became of it, also later.
    func takeBack() async
    /// Asks the box to keep a denial that is not final for so long, from the moment it was given.
    /// `undoEnds` moves when the hub or the box took that.
    func hold(for duration: Duration) async
    /// The denial that is not final once more, with a note or without. No prompt.
    func denyAgain(note: String?) async -> SecondDenial
    func dismissNotice()
}

/// A note the box takes: one plain line of at most 200 characters, or nothing.
public enum DecisionNote {
    public static func isAllowed(_ note: String) -> Bool { PlainLine.isAllowed(note, atMost: Decision.longestNote) }
}

// MARK: - Lists

/// How a list stands. While the hub is unreachable a list keeps its last content.
public enum ListState: Hashable, Sendable {
    case loading
    /// `asOf`: when the hub last answered.
    case loaded(asOf: Date)
    /// The last known content, or none.
    case stale(asOf: Date?, HubProblem)
}

/// A request that is over, for reading only: nothing here can be decided or opened for a decision.
/// How it ended is what the hub reports.
public struct EarlierRequestModel: Hashable, Sendable, Identifiable {
    public let id: String
    public let box: String
    /// Written by cylinder. Only reported by the hub when `content` is `nil`.
    public let title: String
    /// From signed bytes that verify now, the agent's words included. `nil` when they do not, for
    /// example because the box left the roster: then there is no agent text to show.
    public let content: RequestContent?
    public let resolution: ResolutionModel
    public init(id: String, box: String, title: String, content: RequestContent?, resolution: ResolutionModel) {
        self.id = id
        self.box = box
        self.title = title
        self.content = content
        self.resolution = resolution
    }
}

@MainActor
public protocol PendingProviding: AnyObject, Observable {
    var state: ListState { get }
    /// Every request on all boxes that waits for a decision, dangerous ones first, then the
    /// soonest to expire. One that was decided and waits for its box is not in it.
    var requests: [RequestModel] { get }
    /// The same order, for going through them one by one: only what this device may decide, and
    /// those put off with `postpone` at the end.
    var queue: [RequestModel] { get }
    /// The requests put off for later, first put off first.
    var postponed: [String] { get }
    /// Puts a request behind the others of `queue`. It is not an answer: the request keeps running
    /// out. Forgotten when the app ends or when the request changes.
    func postpone(_ requestID: String)
    /// Puts it back in its place.
    func bringBack(_ requestID: String)
    /// When the owner was last asked, for the many times nothing is pending.
    var lastAskedAt: Date? { get }
    /// The last requests that are over, newest first, at most 20. Loaded after `requests` and apart
    /// from them: while that takes time or fails this keeps its last content, or is empty.
    var earlier: [EarlierRequestModel] { get }
    func refresh() async
}

/// Where ending a grant stands. `nil` on a grant nobody is ending.
public enum GrantEnding: Hashable, Sendable {
    case sending
    /// Applies when the box next contacts the hub.
    case waitingForBox(lastSeen: Date?)
    case ended
    case alreadyEnded
    /// The grant is still active.
    case refused(reason: String)
    case expired
    case failed(HubProblem)
}

/// A grant as the hub reports it. Not signed by the box: say so where it is shown.
public struct GrantModel: Hashable, Sendable, Identifiable {
    public let id: GrantRef
    public let state: GrantState
    public let tier: Tier
    /// Written by cylinder.
    public let title: String
    public let summary: String
    /// `nil` is normal for an automatic grant.
    public let explanation: AgentExplanation?
    /// Claimed by the agent.
    public let claimedJob: AgentText?
    /// Claimed by the agent.
    public let claimedHarness: AgentText?
    public let requester: RequesterRole
    public let profile: String?
    public let repos: [String]
    public let mode: String
    public let capabilities: [RequestedCapability]
    public let decidedBy: DecidedBy?
    public let deviceName: String?
    public let parent: GrantRef?
    /// Grants made from this one. They end with it.
    public let children: [GrantRef]
    public let createdAt: Date
    public let lastUsedAt: Date?
    public let idleExpiresAt: Date?
    public let maxExpiresAt: Date?
    public let ending: GrantEnding?
    /// When the box last told the hub about it.
    public let reportedAt: Date
    /// What the owner approved a job's request for: one run, or until the job of `parent` ends.
    /// `nil` for any other grant.
    public let scope: GrantScope?
    /// What the job said it would run. The agent's words.
    public let command: AgentCommand?
    /// When the agent began to use it, right after the approval. `nil` before that. `createdAt` is when
    /// it was asked for.
    public let startedAt: Date?
    /// When it was approved. `nil` from a box of before contract 1.11: then only the request's
    /// `ResolutionModel.at` says it.
    public let decidedAt: Date?
    /// What a partial approval left out. `capabilities`, `repos` and `mode` are what the grant has.
    public let refused: [RequestedCapability]
    public init(
        id: GrantRef, state: GrantState, tier: Tier, title: String, summary: String,
        explanation: AgentExplanation?, claimedJob: AgentText?, claimedHarness: AgentText?,
        requester: RequesterRole, profile: String?, repos: [String], mode: String,
        capabilities: [RequestedCapability], decidedBy: DecidedBy?, deviceName: String?, parent: GrantRef?,
        children: [GrantRef], createdAt: Date, lastUsedAt: Date?, idleExpiresAt: Date?, maxExpiresAt: Date?,
        ending: GrantEnding?, reportedAt: Date, scope: GrantScope? = nil, command: AgentCommand? = nil,
        startedAt: Date? = nil, decidedAt: Date? = nil, refused: [RequestedCapability] = []
    ) {
        self.id = id
        self.state = state
        self.tier = tier
        self.title = title
        self.summary = summary
        self.explanation = explanation
        self.claimedJob = claimedJob
        self.claimedHarness = claimedHarness
        self.requester = requester
        self.profile = profile
        self.repos = repos
        self.mode = mode
        self.capabilities = capabilities
        self.decidedBy = decidedBy
        self.deviceName = deviceName
        self.parent = parent
        self.children = children
        self.createdAt = createdAt
        self.lastUsedAt = lastUsedAt
        self.idleExpiresAt = idleExpiresAt
        self.maxExpiresAt = maxExpiresAt
        self.ending = ending
        self.reportedAt = reportedAt
        self.scope = scope
        self.command = command
        self.startedAt = startedAt
        self.decidedAt = decidedAt
        self.refused = refused
    }
}

/// The automatic grants of one profile, for a list that folds them.
public struct AutomaticGrants: Hashable, Sendable, Identifiable {
    /// `nil`: grants without a profile.
    public let profile: String?
    public let grants: [GrantModel]
    public var id: String? { profile }
    public init(profile: String?, grants: [GrantModel]) {
        self.profile = profile
        self.grants = grants
    }
}

extension GrantsProviding {
    /// Every grant that ends with this one: those made from it, and from those. Without itself.
    public func endingWith(_ grant: GrantRef) -> [GrantRef] {
        let active = grants.filter { $0.state == .active }
        var found: [GrantRef] = []
        var open = [grant]
        while let next = open.popLast() {
            let named = active.first { $0.id == next }?.children ?? []
            for child in active where child.parent == next || named.contains(child.id) {
                guard child.id != grant, !found.contains(child.id) else { continue }
                found.append(child.id)
                open.append(child.id)
            }
        }
        return found
    }

    /// The largest group first.
    public var automaticByProfile: [AutomaticGrants] {
        Dictionary(grouping: grants.filter { $0.tier == .auto }, by: \.profile)
            .map { AutomaticGrants(profile: $0, grants: $1) }
            .sorted { ($1.grants.count, $0.profile ?? "") < ($0.grants.count, $1.profile ?? "") }
    }
}

@MainActor
public protocol GrantsProviding: AnyObject, Observable {
    var state: ListState { get }
    /// Every active grant, `strong`, `word`, `auto`, then newest first. One that was ended here
    /// stays, with its `ending`, until the next `refresh`.
    var grants: [GrantModel] { get }
    /// How many are active, by tier.
    var counts: TierCounts { get }
    func refresh() async
    /// Signs `grant.end` with the auth key and follows it in the grant's `ending`. The screen asks
    /// for confirmation first and names how many grants end with it.
    func end(_ grant: GrantRef) async
}

public enum ActivityFilter: Hashable, Sendable, CaseIterable {
    /// Attention and notable events one by one, routine ones counted.
    case notable
    /// Only what needed the owner or a look.
    case attention
    /// Every event.
    case everything
}

/// An event as the hub reports it. Not signed by the box: say so where it is shown.
public struct ActivityEventModel: Hashable, Sendable, Identifiable {
    /// The hub's `seq`.
    public let id: Int64
    public let level: ActivityLevel
    public let at: Date
    public let box: String
    public let action: String
    public let title: String
    public let detail: String?
    /// Why an orchestrator decided this by itself, instead of `detail`. An agent's words.
    public let orchestratorReason: AgentText?
    public let tier: Tier?
    public let decidedBy: DecidedBy?
    public let deviceName: String?
    /// Claimed by the agent.
    public let claimedJob: AgentText?
    public let profile: String?
    public let grant: GrantRef?
    public let requestID: String?
    /// `detail` as the hub reports it. It goes to where it belongs by `decidedBy`.
    public init(
        id: Int64, level: ActivityLevel, at: Date, box: String, action: String, title: String, detail: String?,
        tier: Tier?, decidedBy: DecidedBy?, deviceName: String?, claimedJob: AgentText?, profile: String?,
        grant: GrantRef?, requestID: String?
    ) {
        self.id = id
        self.level = level
        self.at = at
        self.box = box
        self.action = action
        self.title = title
        let isOrchestrators = decidedBy == .orchestrator
        self.detail = isOrchestrators ? nil : detail
        orchestratorReason = isOrchestrators ? detail.map(AgentText.init) : nil
        self.tier = tier
        self.decidedBy = decidedBy
        self.deviceName = deviceName
        self.claimedJob = claimedJob
        self.profile = profile
        self.grant = grant
        self.requestID = requestID
    }
}

/// The routine events of one box and hour.
public struct ActivityRollupModel: Hashable, Sendable, Identifiable {
    public let id: Int64
    public let from: Date
    public let to: Date
    public let box: String
    public let count: Int
    public let title: String
    public let groups: [ActivityRollup.Group]
    public init(
        id: Int64, from: Date, to: Date, box: String, count: Int, title: String, groups: [ActivityRollup.Group]
    ) {
        self.id = id
        self.from = from
        self.to = to
        self.box = box
        self.count = count
        self.title = title
        self.groups = groups
    }
}

public enum ActivityEntry: Hashable, Sendable, Identifiable {
    case event(ActivityEventModel)
    case rollup(ActivityRollupModel)

    public var id: Int64 {
        switch self {
        case .event(let event): event.id
        case .rollup(let rollup): rollup.id
        }
    }
}

@MainActor
public protocol ActivityProviding: AnyObject, Observable {
    var state: ListState { get }
    var filter: ActivityFilter { get }
    /// `nil`: all boxes.
    var box: String? { get }
    /// Newest first.
    var entries: [ActivityEntry] { get }
    var hasMore: Bool { get }
    /// The hub's daily counts per box, newest day first. Today is there even with no event.
    var days: [DayStats] { get }
    func show(_ filter: ActivityFilter, box: String?) async
    func refresh() async
    func loadMore() async
    /// The events behind a rollup, newest first.
    func events(in rollup: ActivityRollupModel) async throws(HubProblem) -> [ActivityEventModel]
}

public struct BoxModel: Hashable, Sendable, Identifiable {
    /// The name.
    public let id: String
    public let kind: String
    /// `false`: advisory. Agents there could act without an approval.
    public let isEnforced: Bool
    public let keyFingerprint: String
    public let lastSeenAt: Date?
    /// Talked to the hub in the last 3 minutes.
    public let isFresh: Bool
    public let pending: Int
    public let activeGrants: Int
    public init(
        id: String, kind: String, isEnforced: Bool, keyFingerprint: String, lastSeenAt: Date?, isFresh: Bool,
        pending: Int, activeGrants: Int
    ) {
        self.id = id
        self.kind = kind
        self.isEnforced = isEnforced
        self.keyFingerprint = keyFingerprint
        self.lastSeenAt = lastSeenAt
        self.isFresh = isFresh
        self.pending = pending
        self.activeGrants = activeGrants
    }
}

public struct DeviceModel: Hashable, Sendable, Identifiable {
    public let id: String
    public let name: String
    public let platform: DevicePlatform
    public let isThisDevice: Bool
    public let keyFingerprint: String
    public let presence: DevicePresence
    public let tiers: [Tier]
    public let addedAt: Date
    public let lastSeenAt: Date?
    public let lastDecisionAt: Date?
    public init(
        id: String, name: String, platform: DevicePlatform, isThisDevice: Bool, keyFingerprint: String,
        presence: DevicePresence, tiers: [Tier], addedAt: Date, lastSeenAt: Date?, lastDecisionAt: Date?
    ) {
        self.id = id
        self.name = name
        self.platform = platform
        self.isThisDevice = isThisDevice
        self.keyFingerprint = keyFingerprint
        self.presence = presence
        self.tiers = tiers
        self.addedAt = addedAt
        self.lastSeenAt = lastSeenAt
        self.lastDecisionAt = lastDecisionAt
    }
}

/// An approver device came or went, by a roster the owner signed. Shown until dismissed, so that a pairing the owner did not
/// start is noticed.
public struct DeviceNotice: Hashable, Sendable, Identifiable {
    public enum Change: Hashable, Sendable { case added, removed }
    public let id: String
    public let change: Change
    public let deviceName: String
    public let platform: DevicePlatform
    public let at: Date
    public init(id: String, change: Change, deviceName: String, platform: DevicePlatform, at: Date) {
        self.id = id
        self.change = change
        self.deviceName = deviceName
        self.platform = platform
        self.at = at
    }
}

@MainActor
public protocol RosterProviding: AnyObject, Observable {
    var state: ListState { get }
    var boxes: [BoxModel] { get }
    var devices: [DeviceModel] { get }
    var notices: [DeviceNotice] { get }
    func refresh() async
    func dismiss(_ notice: DeviceNotice)
}

// MARK: - Pairing this device

public enum PairingLinkSource: Hashable, Sendable {
    case scanned
    case pasted
    /// Opened by another program: the owner confirms the hub address before anything is sent.
    case openedByAnotherProgram
}

/// A pairing offer that parsed, is not expired and names an address this platform allows.
public struct OfferModel: Hashable, Sendable {
    public let hubAddress: String
    public let ownerFingerprint: String
    public let expiresAt: Date
    public let source: PairingLinkSource
    /// `passcodeOnly`: say that it is weaker and let the owner choose it.
    public let presence: PresenceAvailability
    public init(
        hubAddress: String, ownerFingerprint: String, expiresAt: Date, source: PairingLinkSource,
        presence: PresenceAvailability
    ) {
        self.hubAddress = hubAddress
        self.ownerFingerprint = ownerFingerprint
        self.expiresAt = expiresAt
        self.source = source
        self.presence = presence
    }
}

public enum PairingFailure: Hashable, Sendable {
    case badLink(PairingOfferError)
    case addressNotAllowed(String)
    case offerExpired
    /// Another device claimed this offer first.
    case offerUsed
    /// Neither biometry nor passcode, or a software key where presence is needed.
    case noPresence
    case presenceCancelled
    /// The owner said no on the Mac.
    case rejected
    /// The owner key that came back is not the one in the code, or its roster does not verify.
    case ownerMismatch
    case hub(HubProblem)
    case keys(KeyError)
}

/// Why a device that was paired is not any more.
public enum UnpairedReason: Hashable, Sendable {
    /// Never paired here.
    case fresh
    /// Removed from the roster on the Mac.
    case removedByOwner
    /// The keys cannot be read by this build: another signing team, or a restore.
    case keysUnreadable
    case unpairedHere
    /// Unpaired here while the hub was unreachable: the Mac lists the device until
    /// `removeCommand` runs there.
    case unpairedHereOnly(removeCommand: String)
}

public enum PairingPhase: Hashable, Sendable {
    /// Waiting for a link.
    case idle
    /// Nothing sent and no key made yet.
    case offered(OfferModel)
    /// Making keys, presence prompt, claiming.
    case claiming
    /// Shown until the owner answers on the Mac. The words are computed here.
    case keyCheck(words: [String], ownerFingerprint: String, expiresAt: Date)
    case paired
    /// The new keys are gone. Start again.
    case failed(PairingFailure)
}

@MainActor
public protocol PairingProviding: AnyObject, Observable {
    var phase: PairingPhase { get }
    /// Reads a link. Makes no key and no call. Ignored while this device is paired or pairing.
    func open(link: String, source: PairingLinkSource) async
    /// Makes the keys, claims the offer (one presence prompt) and waits for the owner. Returns when
    /// that is over. Does nothing with a name that `DeviceName.isAllowed` refuses.
    func accept(deviceName: String, presence: DevicePresence) async
    func cancel() async
}

/// The name a device pairs under: one plain line of 1 to 40 characters.
public enum DeviceName {
    public static func isAllowed(_ name: String) -> Bool { DeviceNameImplementation.isAllowed(name) }
    /// The nearest allowed name, for a text field that starts with the system's device name.
    public static func suggestion(from name: String) -> String { DeviceNameImplementation.suggestion(from: name) }
}

// MARK: - The session

/// What a `cylinder-approver://` link asks for.
public enum ApproverLink: Hashable, Sendable {
    case request(id: String)
    case pending
    case pair(link: String)

    /// `nil` for any other link.
    public static func parse(_ url: URL) -> ApproverLink? {
        guard url.scheme?.lowercased() == "cylinder-approver" else { return nil }
        switch url.host() {
        case "request":
            let parts = url.pathComponents.filter { $0 != "/" }
            guard parts.count == 1, isRequestID(parts[0]) else { return nil }
            return .request(id: parts[0])
        case "pending": return .pending
        case "pair": return .pair(link: url.absoluteString)
        default: return nil
        }
    }

    /// `ar_` and 1 to 64 lowercase letters or digits.
    static func isRequestID(_ text: String) -> Bool {
        let id = Array(text.utf8.dropFirst(3))
        return text.hasPrefix("ar_") && (1...64).contains(id.count)
            && id.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x7A).contains($0) }
    }
}

/// Where an opened link leads. A link never decides, and never changes a pairing.
public enum LaunchRoute: Hashable, Sendable {
    /// Show this request, with `SessionProviding.decision(for:)`.
    case request(id: String)
    case pending
    /// `PairingProviding.phase` has the offer or what is wrong with it.
    case pairing
    /// A pairing link, but this device is paired: the owner has to unpair here first. Nothing was
    /// called.
    case alreadyPaired
}

public enum Connection: Hashable, Sendable {
    case connecting
    /// The event stream is open, or was until a few seconds ago.
    case live
    /// Reading may work, changes arrive late.
    case unavailable(HubProblem, since: Date?)

    /// Approve, deny and end are possible.
    public var allowsActions: Bool { self == .live }

    /// The hub says that this device was removed. Any program that answers on the hub's address can
    /// say so, so nothing is deleted yet: ask the owner, then call `forgetPairing`, or `reconnect`
    /// to look again.
    public var saysDeviceWasRemoved: Bool {
        if case .unavailable(.deviceRevoked, _) = self { true } else { false }
    }
}

/// Whether the phone can reach the hub on this Mac, as the Mac itself sees it: it calls its own hub
/// through the tailnet address. Mac only, and only while the hub answers locally.
public enum PhoneAccess: Hashable, Sendable {
    /// Not looked yet, or nothing to look at.
    case unknown
    case reachable
    /// "Your phone cannot reach this Mac."
    case unreachable(HubProblem)
}

/// The paired device itself.
public struct ThisDevice: Hashable, Sendable {
    public let id: String
    public let name: String
    public let keyFingerprint: String
    public let presence: DevicePresence
    public let tiers: [Tier]
    public let hubAddress: String
    public let ownerKeyFingerprint: String
    public init(
        id: String, name: String, keyFingerprint: String, presence: DevicePresence, tiers: [Tier],
        hubAddress: String, ownerKeyFingerprint: String
    ) {
        self.id = id
        self.name = name
        self.keyFingerprint = keyFingerprint
        self.presence = presence
        self.tiers = tiers
        self.hubAddress = hubAddress
        self.ownerKeyFingerprint = ownerKeyFingerprint
    }
}

public enum SessionPhase: Hashable, Sendable {
    case starting
    case unpaired(UnpairedReason)
    case paired(ThisDevice)
    /// The Keychain does not answer now, so whether this device is paired is not known. With
    /// `KeyError.isLocked` say "unlock this device". Call `start` again; do not offer pairing.
    case keysUnavailable(KeyError)
}

extension KeyError {
    /// The device was not unlocked since it started, or the Keychain is locked.
    public var isLocked: Bool { self == .keychain(-25_308) }
}

/// The one object an app holds. Everything a screen reads hangs off it.
@MainActor
public protocol SessionProviding: AnyObject, Observable {
    var phase: SessionPhase { get }
    var connection: Connection { get }
    /// The decide key is gone. Reading and denying still work.
    var mustPairAgainToApprove: Bool { get }
    var phoneAccess: PhoneAccess { get }
    /// What waits, for the menu bar item.
    var menuBar: MenuBarState { get }
    /// How many waiting requests this device may decide, for the badge.
    var badge: Int { get }

    var pairing: any PairingProviding { get }
    var pending: any PendingProviding { get }
    var grants: any GrantsProviding { get }
    var activity: any ActivityProviding { get }
    var roster: any RosterProviding { get }
    var notifications: any NotificationsProviding { get }
    var push: any PushProviding { get }
    /// Whether the next approval asks for Face ID or Touch ID.
    var presence: any PresenceProviding { get }
    /// Follows one request. Ask once per screen and keep the result.
    func decision(for requestID: String) -> any DecisionProviding

    /// Loads the pairing and the cache. Call it at launch, and again after `keysUnavailable`.
    func start() async
    /// Foreground: the event stream runs. Background: it stops, and a decide key is not used.
    ///
    /// iPhone: `false` only for the scene phase `background`. The Face ID prompt itself makes a
    /// scene `inactive`. Mac: `true` once at launch, because the menu bar item is always there.
    func setForeground(_ isForeground: Bool)
    /// "Try again" on an offline screen. Returns when the hub answered or did not.
    func reconnect() async
    /// Handles a `cylinder-approver://` link, also one from a notification. `nil` for any other.
    func open(_ url: URL) async -> LaunchRoute?

    /// For the background refresh task of the iPhone (`BackgroundRefresh`), and when a push arrives:
    /// fetches what waits, posts and removes notifications, writes the widget's data. Uses only the
    /// auth key. `false`: the hub did not answer.
    func refreshInBackground() async -> Bool
    /// A call for a background `URLSession` that ends when something changes, or within 5 minutes.
    /// Call `refreshInBackground` when it ends. `nil` without a pairing or an `https` address.
    func backgroundWait() async -> URLRequest?

    /// After the owner agreed that this device was removed: deletes keys and cache.
    func forgetPairing() async
    /// Tells the hub, then deletes keys and cache, also when the hub does not answer.
    func unpair() async
}

/// Whether the next yes asks for the owner's face or finger. On an iPhone one Face ID can count for five
/// minutes; each approval is still a signature of its own. A Mac asks every time.
@MainActor
public protocol PresenceProviding: AnyObject, Observable {
    /// Until when approvals ask for nothing. `nil`: the next one asks. It never moves later, and becomes
    /// `nil` when the phone locks, after `forget`, and when the time is over.
    var rememberedUntil: Date? { get }
    /// `false`: every approval asks, always.
    var canRemember: Bool { get }
    /// The next approval asks again.
    func forget()
}

extension PresenceProviding {
    /// While this is `false` nothing stands between a touch and the signature: the screen has to ask for
    /// more than a tap.
    public var willAsk: Bool { rememberedUntil == nil }
}

/// Tells that the phone locks. The app has one, because only UIKit knows it.
@MainActor
public protocol LockWatching: AnyObject, Sendable {
    /// Set by the session. Call it when the phone locks, and as soon as you could no longer notice that.
    var onLock: () -> Void { get set }
    /// The app went to the background while a Face ID is remembered: stay awake to watch, or call
    /// `onLock` when that is not possible.
    func appLeft()
    func appIsBack()
}

/// What an app passes in. Everything about the build comes from its Info.plist.
public struct SessionConfiguration: Sendable {
    public let platform: DevicePlatform
    /// For example `iPhone17,1`. Sent with the pairing claim.
    public let deviceModel: String
    /// Where the snapshot goes: Application Support, or the app group container. It is display
    /// only and never holds a key, the owner key or a hub address.
    public let cacheDirectory: URL
    public let keyStore: any KeyStore
    /// Posts and removes the notifications of the app. `nil`: none.
    public let notifier: (any NotificationDelivery)?
    /// `nil` unless the build carries the push entitlement.
    public let push: PushConfiguration?
    /// Lets one Face ID count for five minutes, on an iPhone. `nil`: every approval asks. Pass one only
    /// with screens on which a yes without Face ID takes more than a tap (`PresenceProviding.willAsk`).
    public let lockWatch: (any LockWatching)?
    /// Replaces the network in tests: the fake hub's transport. `nil` in the apps.
    public let transport: (@Sendable (HubEndpoint) -> any HubTransport)?
    public let now: @Sendable () -> Date
    public init(
        platform: DevicePlatform = .current, deviceModel: String, cacheDirectory: URL, keyStore: any KeyStore,
        notifier: (any NotificationDelivery)? = nil, push: PushConfiguration? = nil,
        lockWatch: (any LockWatching)? = nil,
        transport: (@Sendable (HubEndpoint) -> any HubTransport)? = nil,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.platform = platform
        self.deviceModel = deviceModel
        self.cacheDirectory = cacheDirectory
        self.keyStore = keyStore
        self.notifier = notifier
        self.push = push
        self.lockWatch = lockWatch
        self.transport = transport
        self.now = now
    }
}

public enum Sessions {
    @MainActor
    public static func live(_ configuration: SessionConfiguration) -> any SessionProviding {
        SessionsImplementation.live(configuration)
    }
}

// MARK: - Approver devices, on the Mac

/// "Add an approver device" and "remove", which run `cy device pair` and `cy device remove`. The
/// owner-key prompt is shown by `cy`, never by the app.
public enum DeviceAdminPhase: Hashable, Sendable {
    /// `cy` was not found or cannot run: show the command for a terminal.
    case unavailable(command: String)
    case idle
    case starting
    /// Show the link as a QR code.
    case offer(link: String, expiresAt: Date)
    /// A device took the offer. `cy` now asks up to three times, each time with six words of which some
    /// are wrong on purpose; the right ones are only on the device's own screen. There are none here, so
    /// that no screen of this Mac can give them away.
    /// `replaces`: the device id of the same name that goes away.
    case claimed(name: String, platform: DevicePlatform, presence: DevicePresence, replaces: String?)
    case confirmed(deviceID: String)
    case removing(name: String)
    case removed(name: String)
    /// `declined`, `mac`, `signature`, `presence`, or what `cy` said.
    case rejected(reason: String)
    case expired
    case failed(String)
}

@MainActor
public protocol DeviceAdminProviding: AnyObject, Observable {
    var phase: DeviceAdminPhase { get }
    /// The `cy` that runs, for display.
    var cyPath: String? { get }
    /// Only from an explicit click.
    func addDevice() async
    /// Cancels an open offer, or rejects a claimed one.
    func cancel() async
    func removeDevice(named name: String) async
    func reset()
}

public enum DeviceAdmins {
    /// Looks for `cy` in the places where it gets installed. `nil` on iPhone: say that approver
    /// devices are added and removed on the Mac.
    @MainActor
    public static func live() -> (any DeviceAdminProviding)? { DeviceAdminsImplementation.live() }
}

// MARK: - Notifications

/// A local notification: about a request that waits for the owner, or about an approver device that
/// came or went. Nothing else gets one. It has no action except opening the app.
public struct OwnerNotification: Hashable, Sendable, Identifiable {
    /// The identifier to post and remove it under. For a request, its id: the same that a push uses.
    public let id: String
    public let title: String
    public let body: String
    /// What a tap opens, with `SessionProviding.open`. `nil`: just the app.
    public let link: URL?
    public init(id: String, title: String, body: String, link: URL?) {
        self.id = id
        self.title = title
        self.body = body
        self.link = link
    }
}

/// What to do after the lists changed. Each notification is posted once.
public struct NotificationChanges: Hashable, Sendable {
    public let post: [OwnerNotification]
    /// Identifiers of delivered notifications to take away: decided, ended or run out.
    public let remove: [String]
    public let badge: Int
    public init(post: [OwnerNotification], remove: [String], badge: Int) {
        self.post = post
        self.remove = remove
        self.badge = badge
    }
}

/// The app's side: `UNUserNotificationCenter`.
public protocol NotificationDelivery: Sendable {
    func deliver(_ changes: NotificationChanges) async
    /// Whether the owner lets this app post any. `nil`: not known, or the app says so itself.
    func isAllowed() async -> Bool?
}

extension NotificationDelivery {
    public func isAllowed() async -> Bool? { nil }
}

@MainActor
public protocol NotificationsProviding: AnyObject, Observable {
    /// Off: a notification has the tier and the box, nothing else. On: also cylinder's title of
    /// the request. Never the agent's words.
    var showsDetails: Bool { get set }
    /// `false`: the owner turned them off for this app, so nothing reaches him outside of it. `nil`: not known.
    var isAllowed: Bool? { get }
    /// Looks again. Call it when the settings come up, and when the app is back from the system's.
    func refreshPermission() async
}

/// The iPhone's background refresh (`BGAppRefreshTask`). The app registers the task; in it, it asks
/// for the next one and calls `SessionProviding.refreshInBackground`.
public enum BackgroundRefresh {
    /// The earliest the next refresh is worth asking for. iOS decides, often much later.
    public static let earliest: Duration = .seconds(15 * 60)
}

// MARK: - Push

/// What this build may register for push.
public struct PushConfiguration: Hashable, Sendable {
    /// The bundle identifier.
    public let topic: String
    /// `production` or `sandbox`.
    public let environment: String
    public init(topic: String, environment: String) {
        self.topic = topic
        self.environment = environment
    }
}

/// How this device hears of a request while its app is closed. Say in the settings which one it is.
public enum PushReach: Hashable, Sendable {
    /// A Mac, whose app follows the hub for as long as it runs.
    case notNeeded
    /// The hub did not say yet.
    case unknown
    /// The hub has this device's token and sends to it.
    case on
    /// Only the background refresh, which can be late.
    case off(PushGap)
}

/// What push lacks.
public enum PushGap: Hashable, Sendable {
    /// This app was built without it.
    case build
    /// The hub has no key for this app, or Apple does not take the key or this registration.
    case hub
    /// iOS gave the app no token.
    case system
}

@MainActor
public protocol PushProviding: AnyObject, Observable {
    var reach: PushReach { get }
    /// The build has the entitlement, the hub offers push and there is no token yet. Only then ask the
    /// system for one, each time this turns true, and answer with `setToken` or `tokenFailed`.
    var needsToken: Bool { get }
    /// Also when the system gives another one later.
    func setToken(_ token: Data) async
    func tokenFailed()
}

/// The `cy` part of a push. It carries no content and proves nothing.
public struct PushMessage: Hashable, Sendable {
    public let requestID: String
    /// Set when the request is over: call `SessionProviding.refreshInBackground`, which removes its
    /// notification.
    public let state: RequestState?

    /// `nil` for a push this app does not know.
    public init?(_ userInfo: [AnyHashable: Any]) {
        guard let cy = userInfo["cy"] as? [String: Any], cy["v"] as? Int == 1, cy["topic"] as? String == "request",
            let id = cy["id"] as? String, ApproverLink.isRequestID(id)
        else { return nil }
        requestID = id
        state = (cy["state"] as? String).map(RequestState.init(rawValue:))
    }

    /// What a tap opens, also when the extension could not change the push.
    public var link: URL? { URL(string: "cylinder-approver://request/\(requestID)") }
}

/// What a push shows once its request was fetched and checked.
public struct PushArrival: Hashable, Sendable {
    public let title: String
    public let body: String
    /// What waits for this device. `nil`: the hub did not say, so the badge stays.
    public let badge: Int?
    /// No sound and no banner: the owner was told already, or the request ended before he was.
    public let isQuiet: Bool
    /// Only a new, verified, pending strong request can be eligible for Time Sensitive delivery.
    public let isTimeSensitive: Bool
}

/// For the notification service extension.
public enum PushText {
    /// What to show instead of the generic text. `nil`: leave it, because the request could not be
    /// fetched or did not verify.
    public static func rewrite(
        _ message: PushMessage, _ configuration: SessionConfiguration
    ) async -> PushArrival? {
        await PushTextImplementation.rewrite(message, configuration)
    }
}

// MARK: - Outside the app's screens

/// What the Mac's menu bar item depends on. Nothing else changes it.
public struct MenuBarState: Hashable, Sendable {
    public let pending: Int
    public let hasDangerous: Bool
    public init(pending: Int, hasDangerous: Bool) {
        self.pending = pending
        self.hasDangerous = hasDangerous
    }
}

/// What the widget knows: counts and times, no request text.
public struct WidgetSnapshot: Codable, Hashable, Sendable {
    public let pending: Int
    public let nextExpiryAt: Date?
    public let asOf: Date
    public init(pending: Int, nextExpiryAt: Date?, asOf: Date) {
        self.pending = pending
        self.nextExpiryAt = nextExpiryAt
        self.asOf = asOf
    }

    /// What the app wrote last. `nil`: not paired, or never connected.
    public static func load(from cacheDirectory: URL) -> WidgetSnapshot? {
        SnapshotCache(directory: cacheDirectory).widget()
    }

    /// Asks the hub from the widget itself, with the auth key, and else gives what `load` gives.
    public static func fetch(_ configuration: SessionConfiguration) async -> WidgetSnapshot? {
        await WidgetSnapshotImplementation.fetch(configuration)
    }
}

/// One entry of the widget. Always show `asOf` with the count.
public struct WidgetEntryModel: Hashable, Sendable {
    public let date: Date
    /// `nil`: not paired.
    public let pending: Int?
    /// `nil` when nothing waits or that time has passed.
    public let nextExpiryAt: Date?
    public let asOf: Date?

    /// The entries until the data is read again: now, and when the nearest request runs out.
    public static func timeline(for snapshot: WidgetSnapshot?, from now: Date) -> [WidgetEntryModel] {
        guard let snapshot else { return [WidgetEntryModel(date: now, pending: nil, nextExpiryAt: nil, asOf: nil)] }
        let next = snapshot.nextExpiryAt.flatMap { $0 > now ? $0 : nil }
        func entry(_ date: Date, _ next: Date?) -> WidgetEntryModel {
            WidgetEntryModel(date: date, pending: snapshot.pending, nextExpiryAt: next, asOf: snapshot.asOf)
        }
        return [entry(now, next)] + (next.map { [entry($0, nil)] } ?? [])
    }
}

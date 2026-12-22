// The frozen interface of ApproverCore: what the screens read and the actions they call.
//
// The models hold facts, not layout: no order, grouping, navigation or wording for the owner,
// except text that cylinder, a box or an agent wrote. A screen decides all of that. The stores
// are protocols, so screens and previews run on `FixtureSession` and the apps on the real one.
//
// Every value of type `AgentText` was written by an agent. Show it with `Text(verbatim:)` and
// marked as the agent's words. Ask the owner of the scaffold step before you change a declaration.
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
    /// The lifetimes to offer instead of the full one, 5 minutes to the request's maximum.
    public let shorterLifetimes: [Duration]
    /// Set when a box refused an earlier decision and the request can be decided again.
    public let lastRefusal: BoxRefusal?

    /// The signed bytes as readable JSON, unknown fields included.
    public let rawJSON: String
    public let digest: String
    public let boxKeyFingerprint: String?

    public init(
        id: String, box: String, boxIsEnforced: Bool?, content: RequestContent?, failure: VerificationFailure?,
        isSupported: Bool, decidability: Decidability, shorterLifetimes: [Duration], lastRefusal: BoxRefusal?,
        rawJSON: String, digest: String, boxKeyFingerprint: String?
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
    }

    /// From signed fields only: tier `strong` or severity `high`. An unreadable request counts.
    public var isDangerous: Bool {
        guard let content else { return true }
        return content.tier == .strong || content.severity == .high
    }

    public var canApprove: Bool {
        content != nil && failure == nil && isSupported && decidability == .onThisDevice
    }

    public var canDeny: Bool { decidability == .onThisDevice }

    /// The risk lines the owner has to acknowledge before approve: every line that is not `info`,
    /// on a dangerous request. Empty otherwise.
    public var risksToAcknowledge: Set<RiskModel.ID> {
        guard isDangerous, let content else { return [] }
        return Set(content.risks.filter { $0.level != .info }.map(\.id))
    }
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
    public let note: String?
    public init(
        state: RequestState, decision: DecisionVerdict?, decidedBy: DecidedBy, deviceName: String?, at: Date,
        note: String?
    ) {
        self.state = state
        self.decision = decision
        self.decidedBy = decidedBy
        self.deviceName = deviceName
        self.at = at
        self.note = note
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
    public init(decision: DecisionVerdict, at: Date, digest: String, grant: GrantRef?) {
        self.decision = decision
        self.at = at
        self.digest = digest
        self.grant = grant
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
    /// Decided here and confirmed by the box.
    case decidedHere(DecisionReceipt)
    /// Sent. The box has not confirmed yet.
    case waitingForBox(DecisionReceipt, boxLastSeen: Date?)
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

/// What the owner chose along with approve.
public struct ApprovalInput: Hashable, Sendable {
    /// Must contain `RequestModel.risksToAcknowledge`, or nothing is signed.
    public var acknowledged: Set<RiskModel.ID>
    /// One of `RequestModel.shorterLifetimes`, `nil` for the full lifetime.
    public var lifetime: Duration?
    /// One line of at most 200 characters. The agent reads it.
    public var note: String?
    public init(acknowledged: Set<RiskModel.ID> = [], lifetime: Duration? = nil, note: String? = nil) {
        self.acknowledged = acknowledged
        self.lifetime = lifetime
        self.note = note
    }
}

/// One request on screen, followed live. The only place that can approve.
@MainActor
public protocol DecisionProviding: AnyObject, Observable {
    var requestID: String { get }
    /// `nil` while loading, and when it could not be loaded.
    var request: RequestModel? { get }
    var phase: DecisionPhase { get }
    var notice: DecisionNotice? { get }
    /// Rises when other bytes than before are shown. Clear acknowledgements when it changes.
    var revision: Int { get }

    func reload() async
    /// Shows the presence prompt once, then signs and sends. Does nothing unless `phase` is
    /// `open`, `canApprove` holds, every risk is acknowledged and the hub is reachable. Call it
    /// only from the request screen, not in its first second.
    func approve(_ input: ApprovalInput) async
    /// No prompt.
    func deny(note: String?) async
    /// After `notDelivered`: the identical signed decision again.
    func sendAgain() async
    func dismissNotice()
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

@MainActor
public protocol PendingProviding: AnyObject, Observable {
    var state: ListState { get }
    /// Every pending request on all boxes, dangerous ones first, then the soonest to expire.
    var requests: [RequestModel] { get }
    /// When the owner was last asked, for the many times nothing is pending.
    var lastAskedAt: Date? { get }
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
    public init(
        id: GrantRef, state: GrantState, tier: Tier, title: String, summary: String,
        explanation: AgentExplanation?, claimedJob: AgentText?, claimedHarness: AgentText?,
        requester: RequesterRole, profile: String?, repos: [String], mode: String,
        capabilities: [RequestedCapability], decidedBy: DecidedBy?, deviceName: String?, parent: GrantRef?,
        children: [GrantRef], createdAt: Date, lastUsedAt: Date?, idleExpiresAt: Date?, maxExpiresAt: Date?,
        ending: GrantEnding?, reportedAt: Date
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
    }
}

@MainActor
public protocol GrantsProviding: AnyObject, Observable {
    var state: ListState { get }
    /// Every active grant, `strong`, `word`, `auto`, then newest first.
    var grants: [GrantModel] { get }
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
    public let tier: Tier?
    public let decidedBy: DecidedBy?
    public let deviceName: String?
    /// Claimed by the agent.
    public let claimedJob: AgentText?
    public let profile: String?
    public let grant: GrantRef?
    public let requestID: String?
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
        self.detail = detail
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

/// An approver device came or went. Shown until dismissed, so that a pairing the owner did not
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
    /// Reads a link. Makes no key and no call. Ignored while this device is paired.
    func open(link: String, source: PairingLinkSource) async
    /// Makes the keys, claims the offer (one presence prompt) and waits for the owner.
    func accept(deviceName: String, presence: DevicePresence) async
    func cancel() async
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
            guard parts.count == 1, parts[0].hasPrefix("ar_") else { return nil }
            return .request(id: parts[0])
        case "pending": return .pending
        case "pair": return .pair(link: url.absoluteString)
        default: return nil
        }
    }
}

public enum Connection: Hashable, Sendable {
    case connecting
    /// The event stream is open.
    case live
    /// Reading may work, changes arrive late.
    case unavailable(HubProblem, since: Date?)

    /// Approve, deny and end are possible.
    public var allowsActions: Bool { self == .live }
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
}

/// The one object an app holds. Everything a screen reads hangs off it.
@MainActor
public protocol SessionProviding: AnyObject, Observable {
    var phase: SessionPhase { get }
    var connection: Connection { get }
    /// The decide key is gone. Reading and denying still work.
    var mustPairAgainToApprove: Bool { get }

    var pairing: any PairingProviding { get }
    var pending: any PendingProviding { get }
    var grants: any GrantsProviding { get }
    var activity: any ActivityProviding { get }
    var roster: any RosterProviding { get }
    /// Follows one request. Ask once per screen and keep the result.
    func decision(for requestID: String) -> any DecisionProviding

    /// Loads the pairing and the cache. Call once at launch.
    func start() async
    /// Foreground: the event stream runs. Background: it stops, and a decide key is not used.
    func setForeground(_ isForeground: Bool)
    /// "Try again" on an offline screen.
    func reconnect() async
    /// Tells the hub, then deletes keys and cache, also when the hub does not answer.
    func unpair() async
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
    /// Replaces the network in tests: the fake hub's transport. `nil` in the apps.
    public let transport: (any HubTransport)?
    public let now: @Sendable () -> Date
    public init(
        platform: DevicePlatform = .current, deviceModel: String, cacheDirectory: URL, keyStore: any KeyStore,
        transport: (any HubTransport)? = nil, now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.platform = platform
        self.deviceModel = deviceModel
        self.cacheDirectory = cacheDirectory
        self.keyStore = keyStore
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
    /// Compare the words with the device's screen, then confirm in the prompt of `cy`.
    /// `replaces`: the device id of the same name that goes away.
    case claimed(
        name: String, platform: DevicePlatform, presence: DevicePresence, words: [String], replaces: String?)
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
}

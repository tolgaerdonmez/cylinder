// One request that waits, in both apps: what is drawn of it, what was set on it, and on the iPhone how it moves.
import ApprovalProtocol
import ApproverCore
import HubClient
import Observation
import SwiftUI

/// Why a card does not go to a side.
enum Block: Equatable {
    /// Of a request that can be allowed in part nothing is ticked that needs a yes.
    case nothingAllowed
    /// So many ticks are missing on one that takes only everything.
    case ticksMissing(Int)
    /// "Only this run" or "Until the job ends" is not picked.
    case scope
    /// It can only be denied.
    case denyOnly
    /// Another device decides it.
    case elsewhere
    /// In its first moment on screen, so that a swipe meant for the card before does not hit it.
    case tooSoon
    case connecting
    case notConnected
    case pairAgain
    /// It is answered already, and the answer has to go out.
    case signed
    /// It is over, or not loaded yet.
    case nothingToDecide
}

/// What is on screen of a request. An answer names exactly this, and the core signs nothing else.
struct Drawn: Equatable {
    let request: RequestModel
    let ticks: Set<Int>
    let answer: ApprovalAnswer
    let scope: GrantScope?

    @MainActor init(_ request: RequestModel, _ decision: (any DecisionProviding)?) {
        self.request = request
        ticks = Self.signed(decision?.phase, request) ?? decision?.confirmed ?? request.startingTicks
        answer = request.answer(with: ticks)
        scope = decision == nil ? request.scopes?.preselected : decision?.scope
    }

    /// After a yes from here: what was signed. The core sets the ticks back once a request is over.
    private static func signed(_ phase: DecisionPhase?, _ request: RequestModel) -> Set<Int>? {
        let receipt: DecisionReceipt
        switch phase {
        case .decidedHere(let own)?, .waitingForBox(let own, _)?, .held(let own)?: receipt = own
        default: return nil
        }
        guard receipt.decision == .approve, let all = request.verifiedContent?.capabilities else { return nil }
        let allowed = Set(receipt.allowed.map(\.capability))
        return request.tickable.filter { all.indices.contains($0) && allowed.contains(all[$0].capability) }
    }

    var content: RequestContent? { request.verifiedContent }
    /// Something of it is refused, and something is allowed.
    var isPartial: Bool { !answer.refused.isEmpty && answer.ticked > 0 }

    /// Something to pick. One harmless thing is no choice: it is a yes or a no.
    var hasTicks: Bool { request.tickable.count > 1 || !request.tickable.isEmpty && request.isDangerous }

    /// What is allowed or refused by itself, each thing once. The rest comes along with these.
    var own: [Int] {
        guard let partial = request.partial else { return Array((content?.capabilities ?? []).indices) }
        return partial.pickable.filter { partial.same(as: $0).min() == $0 }.sorted()
    }

    /// Of `positions` those with a tick, each once, in cylinder's words.
    func things(_ positions: Set<Int>) -> [RequestedCapability] {
        let all = content?.capabilities ?? []
        return positions.intersection(request.partial?.pickable ?? Set(all.indices)).sorted()
            .filter { all.indices.contains($0) }.map { all[$0] }
            .reduce(into: []) { if !$0.contains($1) { $0.append($1) } }
    }
}

@MainActor @Observable
final class Card: Identifiable {
    enum Motion { case resting, asking, leaving }
    /// What the owner can do with it.
    enum Stand: Equatable {
        case loading
        case open
        /// Signed here, and it did not arrive.
        case notDelivered(DecisionVerdict)
        /// On its way to its box, or held there: it does not count yet.
        case waitingForBox
        case over
    }

    nonisolated let id: String
    /// What `take` last drew from the list or the decision. The card keeps showing these bytes
    /// until the deck takes the next ones.
    private var storedDrawn: Drawn?
    /// What is on screen now. Before the first `take` has a request, the one the decision already
    /// has is drawn with it, so that its phase and its request are never one without the other.
    var drawn: Drawn? {
        if let storedDrawn { return storedDrawn }
        if let request = decision?.request { return Drawn(request, decision) }
        return nil
    }
    /// Made when the app follows it live.
    private(set) var decision: (any DecisionProviding)?
    /// In the hub's list of what waits, at the last look.
    var isListed: Bool
    /// He answered it here, and has to hear when that comes to nothing.
    var isAnswered = false
    /// He took his answer back, and the box has not said yet what came of that.
    var isTakingBack = false
    @ObservationIgnored var askedBackAt = Date.distantPast
    /// As it was before his answer: the box's last refusal, to tell a new one from it, and his note.
    @ObservationIgnored var before: (refusal: BoxRefusal?, note: String) = (nil, "")
    /// He was told that his note came too late.
    @ObservationIgnored var knowsOfItsNote = false
    /// It waits again, and the hub's list does not have it yet.
    var isAhead = false
    /// It lay on top and could be decided. One that was over when a link opened it was asked for, and stays.
    var wasOpen = false
    /// He touched it after it was over: he reads it, and puts it away himself.
    var stays = false
    /// It is over, says so, and goes by itself at the end of this.
    var goes: DateInterval?

    // What he set.
    var note = ""
    var lifetime: Duration?
    var showsExact = false

    // How it moves.
    /// How far it is from its place.
    var x: CGFloat = 0
    /// Letting go now does this. `nil`: letting go puts it back.
    var armed: DecisionVerdict?
    /// Far enough for a yes and held there, 0 to 1. Only while no Face ID follows.
    var hold: CGFloat = 0
    /// The hold was long enough.
    var isHeld = false
    var motion = Motion.resting
    /// How hard it is pulled against something that holds it, 0 to 1, and what holds it.
    var strain: CGFloat = 0
    var strainedBy: Block?
    /// Rises with each blocked try.
    var bumps = 0
    /// For a moment after it: the missing things show themselves.
    var showsMissing = false
    var opacity = 1.0
    /// How high it would like to be.
    var height: CGFloat = 0
    /// Said once on its upper edge, after a try that did not work.
    var said: String?
    /// Rises when other bytes came: the page goes to its top.
    private(set) var renewals = 0

    @ObservationIgnored private var revision = 0

    init(_ id: String, _ request: RequestModel? = nil) {
        self.id = id
        storedDrawn = request.map { Drawn($0, nil) }
        isListed = request != nil
    }

    /// Back in its place, as it lay before anything was done with it.
    func layBack() { (x, opacity, armed, hold, motion) = (0, 1, nil, 0, .resting) }

    /// It leans to the side it goes to.
    var tilt: Angle { .degrees(Double(max(-1.6, min(1.6, x / 128))) * 4) }

    var request: RequestModel? { drawn?.request }
    var content: RequestContent? { drawn?.content }
    var phase: DecisionPhase { decision?.phase ?? .open }
    /// How long its box holds an answer. `nil`: an answer counts at once.
    var undoTime: Duration? { (decision?.request ?? request)?.undoTime }

    var stand: Stand {
        switch phase {
        case .loading: .loading
        case .open, .working: .open
        case .notDelivered(let verdict, _): .notDelivered(verdict)
        case .waitingForBox, .held: .waitingForBox
        default: .over
        }
    }

    /// Somebody else answered it, or it ended, while he had it before him.
    var endedElsewhere: Bool {
        switch phase {
        case .decidedElsewhere, .expired, .withdrawn: wasOpen
        default: false
        }
    }

    func open(_ session: any SessionProviding) {
        guard decision == nil else { return }
        let decision = session.decision(for: id)
        self.decision = decision
        revision = decision.revision
        _ = take(nil)
    }

    /// Draws what the core holds now, `listed` while nobody opened it. `true`: it is not the request that
    /// was on screen, or there is nothing to decide any more, so a movement under way ends here.
    func take(_ listed: RequestModel?) -> Bool {
        let before = storedDrawn?.request
        if let new = (decision?.request ?? (decision == nil ? listed : nil)).map({ Drawn($0, decision) }),
            new != storedDrawn
        {
            storedDrawn = new
        }
        guard let decision else { return before != nil && before != storedDrawn?.request }
        if decision.revision != revision {
            revision = decision.revision
            renewals += 1
            (note, lifetime, showsExact, said) = ("", nil, false, nil)
            return true
        }
        return before != nil && before != storedDrawn?.request
    }

    /// What goes with a yes.
    var options: ApprovalOptions {
        ApprovalOptions(
            lifetime: lifetime, note: NoteText.toSend(note), scope: drawn?.scope, refused: drawn?.answer.refused ?? [])
    }

    /// Why there is no yes now.
    func blockOfYes(_ connection: Connection) -> Block? {
        guard let request, stand == .open else { return stand == .loading || stand == .over ? .nothingToDecide : .signed }
        if request.decidability != .onThisDevice { return .elsewhere }
        guard request.canApprove else { return .denyOnly }
        return switch decision?.readiness {
        case .ready?: nil
        case .pairAgain?: .pairAgain
        case .notConnected?: connection == .connecting ? .connecting : .notConnected
        case .unconfirmed(let missing)?: .ticksMissing(missing.count)
        case .noScopePicked?: .scope
        case .nothingAllowed?: .nothingAllowed
        case .settling?, .notPossible?, nil: .tooSoon
        }
    }

    /// Why there is no no.
    func blockOfNo(_ connection: Connection) -> Block? {
        guard let request, stand == .open else { return stand == .loading || stand == .over ? .nothingToDecide : .signed }
        if !request.canDeny { return .elsewhere }
        if !connection.allowsActions { return connection == .connecting ? .connecting : .notConnected }
        return nil
    }
}

/// What just happened here, for a few seconds: the place for undo and for ending at once.
@MainActor @Observable
final class Outcome: Identifiable {
    enum Stage {
        /// The answer does not count yet, and can be taken back.
        case undo
        /// He took it back, and the box has not said yet what came of that.
        case takingBack
        /// Nothing to take back.
        case sent
    }
    /// What came of taking it back.
    enum End {
        /// The request waits again.
        case back
        case tooLate
        case failed
    }
    /// What came of the note that goes with a denial.
    enum Note { case arrived, tooLate, lost }

    let verdict: DecisionVerdict
    let card: Card
    /// The ring runs from here to `until`.
    var from: Date
    var until: Date
    var stage: Stage
    /// While a note is written, the time stands still.
    var isHeld = false
    /// The ring is never longer than this, however long the box keeps the answer.
    var most = Date.distantFuture
    var end: End?
    var note: Note?
    /// Nothing on it can be pressed: a moment ago something else was in its place.
    var isQuiet = false
    @ObservationIgnored var quietUntil = Date.distantPast
    /// The access of this approval, once he ended it from here.
    var ended: GrantRef?
    /// The hub does not list that access.
    var isUnlisted = false

    init(_ verdict: DecisionVerdict, _ card: Card, _ stage: Stage, lasting time: Duration) {
        self.verdict = verdict
        self.card = card
        self.stage = stage
        from = .now
        until = .now + time / .seconds(1)
    }

    /// `ends` is when the box counts the answer.
    func runs(until ends: ContinuousClock.Instant) {
        let date = min(most, .now + (ends - .now) / .seconds(1))
        // The two clocks are read one after the other.
        if abs(date.timeIntervalSince(until)) > 0.05 { until = date }
    }
}

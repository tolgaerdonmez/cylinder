// One request on screen. The rule this file protects: what was shown is what is signed, and only a
// verified request that this device may decide is approved.
//
// `checked` holds the signed bytes with the result of the checks. The model on screen is made from
// it, the decision is made from it, and an approval has to name that same model.
import ApprovalKeys
import ApprovalProtocol
import CryptoKit
import Foundation
import HubClient
import Observation

@MainActor
@Observable
final class DecisionFlow: DecisionProviding {
    /// What the flow asks of the session.
    struct Surroundings {
        var refreshRoster: () async -> Void = {}
        var boxLastSeen: (String) -> Date? = { _ in nil }
        /// The decide key turned out to be gone.
        var decideKeyIsGone: () -> Void = {}
        /// `true` while a decision is under way or not delivered, so that it outlives its screen.
        var keep: (DecisionFlow, Bool) -> Void = { _, _ in }
        /// Something was decided: the lists are old.
        var decided: () -> Void = {}
        /// The owner takes his answer back.
        var takesBack: () -> Void = {}
    }

    /// A signed decision that was sent or is to be sent. A retry sends this object again.
    private struct Sent {
        let signed: SignedObject
        let decision: Decision
        /// Of the request it answers.
        let digest: RequestDigest
        /// The box's last refusal before this decision, to tell a new one from it.
        let refusalBefore: BoxRefusal?
        var verdict: DecisionVerdict { decision.decision }
    }

    let requestID: String
    private(set) var request: RequestModel?
    private(set) var phase: DecisionPhase = .loading {
        didSet { surroundings.keep(self, isUnderWay) }
    }
    private(set) var notice: DecisionNotice?
    private(set) var revision = 0
    private(set) var confirmed: Set<Int> = []
    private(set) var scope: GrantScope?
    private(set) var isSettled = false
    private(set) var isSending = false
    private(set) var undoEnds: ContinuousClock.Instant?
    private(set) var takingBack: TakingBack?
    private var isOnScreen = false
    /// Shared with the session: the decide key is gone.
    private let keys: DecideKeyState

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private let presence: RememberedPresence
    @ObservationIgnored private let surroundings: Surroundings
    @ObservationIgnored private var checked: CheckedRequest?
    @ObservationIgnored private var row: HubRequest?
    @ObservationIgnored private var sent: Sent?
    /// When the answer that is not final was given.
    @ObservationIgnored private var given: ContinuousClock.Instant?
    /// How long this device asked for. The box may have less left, never more that counts.
    @ObservationIgnored private var limit: ContinuousClock.Instant?
    /// Of the last answer signed here. A box takes none that is not later than the one before.
    @ObservationIgnored private var lastDecidedAt: UnixMs?
    /// The command that takes the answer back.
    @ObservationIgnored private var undoID: String?
    /// What is sent about an answer goes one after the other: the hub has to have the answer first.
    @ObservationIgnored private var line: Task<Void, Never>?
    /// Other bytes came, and `request` is still the old one.
    @ObservationIgnored private var mustStartAgain = false
    /// This device answered, and the answer did not count.
    @ObservationIgnored private var answerDropped = false
    @ObservationIgnored private var signing: Task<SignedObject, any Error>?
    @ObservationIgnored private var settling: Task<Void, Never>?
    @ObservationIgnored private var expiry: Task<Void, Never>?
    @ObservationIgnored private lazy var refresher = Refresher { [weak self] in await self?.load() }

    init(
        _ requestID: String, link: HubLink, keys: DecideKeyState, presence: RememberedPresence,
        _ surroundings: Surroundings
    ) {
        self.requestID = requestID
        self.link = link
        self.presence = presence
        self.keys = keys
        self.surroundings = surroundings
    }

    private var isUnderWay: Bool {
        switch phase {
        case .working, .notDelivered, .waitingForBox, .held: true
        default: false
        }
    }

    // MARK: Loading

    func reload() async { await refresher.run() }

    private func load() async {
        do {
            let id = requestID
            let row = try await link.call { try await $0.request(id) }
            if needsNewerRoster(row) { await surroundings.refreshRoster() }
            if link.mustAsk(about: (row.signed == nil ? checked : Verifier.check(row, link))?.request) {
                await link.askWhatItTakes()
            }
            take(row)
            // After a gap in the event stream. Not awaited: its answer makes this load again.
            if takingBack == .waitingForBox { Task { await askForTakeBack() } }
        } catch {
            guard !error.isMoot else { return }
            if error.refusal?.code == .notFound {
                // Hubs forget. What was decided here stays on screen.
                if request == nil || phase == .open { finish(.notFound) }
            } else if request == nil {
                phase = .unavailable(error.problem)
            }
        }
    }

    private func needsNewerRoster(_ row: HubRequest) -> Bool {
        Verifier.check(row, link)?.mayNeedNewerRoster ?? false
    }

    /// The hub started its numbers again, so an old number says nothing.
    func forgetOrder() { row = nil }

    /// Takes what the hub says about the request now. An older answer that arrives late is dropped.
    func take(_ row: HubRequest) {
        guard row.id == requestID else {
            if request == nil { phase = .unavailable(.other("The hub answered with another request.")) }
            return
        }
        if let known = self.row, row.seq < known.seq { return }
        // An error answer may leave the signed bytes out. Then those on screen stay.
        if row.signed != nil || checked == nil {
            guard let checked = Verifier.check(row, link) else { return }
            show(checked, row)
        }
        self.row = row
        rebuild()
        follow(row)
    }

    private func show(_ new: CheckedRequest, _ row: HubRequest) {
        let old = checked
        checked = new
        guard let old, old.signed.bodyB64 != new.signed.bodyB64 else {
            if old == nil { settle() }
            return
        }
        // Other bytes: nothing the owner did so far was about them.
        startAgain()
        mustStartAgain = true
    }

    private func startAgain() {
        signing?.cancel()
        forgetAnswer()
        forgetSent()
        revision += 1
        notice = .changed
        if isUnderWay { phase = .open }
        settle()
    }

    /// Nothing given here waits for a box any more.
    private func forgetSent() {
        (sent, given, limit, undoID) = (nil, nil, nil, nil)
        if undoEnds != nil { undoEnds = nil }
        if takingBack != nil { takingBack = nil }
    }

    /// What the owner ticked and picked.
    private func forgetAnswer() {
        confirmed = request?.startingTicks ?? []
        scope = request?.scopes?.preselected
    }

    /// The model again from the same bytes, for example under a newer roster.
    func rebuild() {
        guard let row, let signed = checked?.signed, let roster = link.roster else { return }
        let checked = Verifier.request(signed, expectedID: requestID, roster: roster)
        self.checked = checked
        let model = RequestModel(checked, row: row, link: link)
        let old = request
        if model != request { request = model }
        // Another offer moves what is on screen, and ticks for one say nothing about the other.
        if old == nil || mustStartAgain || model.partial != old?.partial { confirmed = model.startingTicks }
        let isOffered = scope.map { model.scopes?.choices.contains($0) ?? false } ?? false
        if mustStartAgain || !isOffered { scope = model.scopes?.preselected }
        mustStartAgain = false
        if model.scopes != old?.scopes || model.partial != old?.partial { settle() }
    }

    // MARK: Where it stands

    private func follow(_ row: HubRequest) {
        watchExpiry()
        switch row.state {
        case .pending: followPending(row)
        case .submitted, .approved, .denied:
            guard let resolution = row.resolution else { return finish(.unavailable(.appTooOld)) }
            if let receipt = receipt(for: resolution) {
                notice = nil
                if row.state == .submitted {
                    // He answered before the app had heard from its hub what it can do.
                    if limit == nil, let given, let time = request?.undoTime { limit = given + time }
                    if let held = resolution.held {
                        undoEnds = limit.map { min($0, .now + .milliseconds(held.leftMs)) }
                        phase = .held(receipt)
                    } else {
                        undoEnds = limit
                        phase = .waitingForBox(receipt, boxLastSeen: surroundings.boxLastSeen(row.box))
                    }
                } else {
                    let was = takingBack
                    finish(.decidedHere(receipt))
                    if let was { takingBack = was == .failed ? .failed : .tooLate }
                }
            } else {
                answerDropped = answerDropped || sent != nil
                finish(.decidedElsewhere(model(resolution, row.state), answerDropped: answerDropped))
            }
        case .expired, .withdrawn:
            if let refusal = request?.lastRefusal, refusal.device == link.deviceID, refusal.device != nil {
                finish(.refusedByBox(refusal))
            } else {
                finish(row.state == .expired ? .expired : .withdrawn)
            }
        default: finish(.unavailable(.appTooOld))
        }
    }

    private func followPending(_ row: HubRequest) {
        if isExpired { return finish(.expired) }
        let isRefused = sent.map { row.lastRefusal != nil && row.lastRefusal != $0.refusalBefore } ?? false
        switch phase {
        case .working, .notDelivered: guard isRefused else { return }
        case .waitingForBox, .held, .decidedHere: break
        default:
            forgetSent()
            phase = .open
            return
        }
        // It can be decided again. Taken back it is as it was before the answer. When the box refused,
        // `lastRefusal` says why, and he starts anew.
        if isRefused || takingBack == nil { forgetAnswer() }
        forgetSent()
        settle()
        phase = .open
    }

    private func finish(_ phase: DecisionPhase) {
        signing?.cancel()
        forgetSent()
        confirmed = request?.startingTicks ?? []
        self.phase = phase
    }

    private var isExpired: Bool { (request?.expiresAt ?? row?.expiresAt.date).map { $0 <= link.now } ?? false }

    private func watchExpiry() {
        expiry?.cancel()
        guard let end = request?.expiresAt ?? row?.expiresAt.date else { return }
        let wait = min(max(0.05, end.timeIntervalSince(link.now)), 86_400)
        expiry = Task { [weak self] in
            guard (try? await Task.sleep(for: .seconds(wait), clock: .continuous)) != nil else { return }
            self?.checkExpiry()
        }
    }

    /// Ends a request that ran out while its screen is open.
    func checkExpiry() {
        guard row?.state == .pending else { return }
        guard isExpired else { return watchExpiry() }
        switch phase {
        case .open, .working, .notDelivered: finish(.expired)
        default: break
        }
    }

    /// The receipt, when the hub's answer holds a decision this device signed for these bytes.
    private func receipt(for resolution: Resolution) -> DecisionReceipt? {
        guard let checked, let me = link.me else { return nil }
        guard let signed = resolution.signed, let body = signed.body else { return firstDenial(resolution) }
        var mine: Decision?
        if signed == sent?.signed {
            mine = sent?.decision
        } else if signed.key == me.authKey || signed.key == me.decideKey, let roster = link.roster,
            let request = checked.request,
            let decision = try? Verifier.decision(
                signed, for: checked, box: request.box, roster: roster, isPending: true, now: request.createdAt)
        {
            mine = decision
        }
        guard let mine, let verdict = resolution.decision, mine.decision == verdict else { return nil }
        lastDecidedAt = max(lastDecidedAt ?? mine.decidedAt, mine.decidedAt)
        let request = verdict == .approve ? checked.request : nil
        let subject = request?.subject
        // Without a scope a box takes one run.
        let scope = mine.constraints?.scope ?? (subject?.scopes == nil ? nil : .once)
        // From the bytes that were signed, not from what the screen had.
        let allowed = request?.allowed(by: mine) ?? []
        let capabilities = request.map { Array($0.prompt.capabilities.enumerated()) } ?? []
        return DecisionReceipt(
            decision: verdict, at: resolution.at.date, digest: RequestDigest(ofBody: body).description,
            grant: (subject?.grant).map { GrantRef(box: checked.request?.box ?? "", id: $0) }, scope: scope,
            allowed: capabilities.filter { allowed.contains($0.offset) }.map(\.element),
            refused: capabilities.filter { !allowed.contains($0.offset) }.map(\.element))
    }

    /// Of two denials the first one counted, and the hub no longer has it: it says only that this device denied.
    /// That is taken as it is, because a denial was signed here. An approval never is.
    private func firstDenial(_ resolution: Resolution) -> DecisionReceipt? {
        guard resolution.decision == .deny, resolution.decidedBy == .device, let device = resolution.device,
            device == link.deviceID
        else { return nil }
        if case .decidedHere(let known) = phase, known.decision == .deny { return known }
        guard let sent, sent.verdict == .deny, let body = sent.signed.body else { return nil }
        return DecisionReceipt(
            decision: .deny, at: resolution.at.date, digest: DecisionRef.digest(ofBody: body), grant: nil,
            noteIsLost: sent.decision.note != nil && resolution.note == nil)
    }

    private func model(_ resolution: Resolution, _ state: RequestState) -> ResolutionModel {
        ResolutionModel(
            state: state, decision: resolution.decision, decidedBy: resolution.decidedBy,
            deviceName: resolution.deviceName.map(PlainLine.clean) ?? link.deviceName(resolution.device),
            at: resolution.at.date, note: resolution.note.map(PlainLine.clean))
    }

    // MARK: On screen

    func setOnScreen(_ isOnScreen: Bool) {
        guard isOnScreen != self.isOnScreen else { return }
        self.isOnScreen = isOnScreen
        if !isOnScreen { takePromptDown() }
        settle()
    }

    /// Without the foreground there is no prompt, and the first second starts again.
    func foregroundChanged() {
        if !link.isForeground { takePromptDown() }
        settle()
    }

    /// A deny goes on: it has no prompt, and the owner has already said it.
    private func takePromptDown() {
        if phase == .working(.approve) { signing?.cancel() }
    }

    /// Approve starts to work one second after these bytes appeared.
    func settle() {
        settling?.cancel()
        isSettled = false
        guard isOnScreen, link.isForeground, checked != nil else { return }
        settling = Task { [weak self, pace = link.pace.settle] in
            guard (try? await Task.sleep(for: pace)) != nil else { return }
            self?.isSettled = true
        }
    }

    func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel) {
        guard isStill(shown), phase == .open, shown.tickable.contains(capability) else { return }
        // The same thing listed twice is one thing.
        let same = shown.partial?.same(as: capability) ?? [capability]
        if isConfirmed { confirmed.formUnion(same) } else { confirmed.subtract(same) }
    }

    var answer: ApprovalAnswer {
        request?.answer(with: confirmed)
            ?? ApprovalAnswer(allowed: [], refused: [], ticked: 0, tickable: 0, worksAsApp: false)
    }

    func pick(_ scope: GrantScope, of shown: RequestModel) {
        guard isStill(shown), phase == .open, scope != self.scope, shown.scopes?.choices.contains(scope) ?? false
        else { return }
        self.scope = scope
        settle()
    }

    func dismissNotice() { notice = nil }

    private func isStill(_ shown: RequestModel) -> Bool {
        // That it can be taken back may be known a moment later than the rest. It is in the same signed bytes,
        // and changes nothing about what is signed here.
        var shown = shown
        shown.undoTime = request?.undoTime
        if shown == request { return true }
        notice = .changed
        return false
    }

    var readiness: ApprovalReadiness {
        guard phase == .open, let request, request.canApprove else { return .notPossible }
        if keys.isGone { return .pairAgain }
        guard link.isLive else { return .notConnected }
        let missing = request.capabilitiesToConfirm.subtracting(confirmed)
        guard missing.isEmpty else { return .unconfirmed(missing) }
        guard request.givesSomething(confirmed) else { return .nothingAllowed }
        if request.scopes != nil, scope == nil { return .noScopePicked }
        guard isSettled, isOnScreen, link.isForeground else { return .settling }
        return .ready
    }

    // MARK: Deciding

    func approve(_ shown: RequestModel, _ options: ApprovalOptions) async {
        guard isStill(shown), readiness == .ready, !isExpired, let checked, let pairing = link.pairing,
            let request = checked.request, checked.digest.description == shown.digest,
            shown.allows(options, picked: scope, ticks: confirmed)
        else { return }
        // What the hub or the box would not take is left out. The box then takes one run.
        let named = shown.scopes?.isSent == true ? scope : nil
        // From the verified bytes, for the ticks on screen. `nil` when nothing is refused.
        let list = shown.partial == nil ? nil : request.partialChoice?.list(for: confirmed)
        guard (list == nil) == options.refused.isEmpty else { return }
        let constraints: DecisionConstraints? =
            options.lifetime == nil && named == nil && list == nil
            ? nil
            : DecisionConstraints(maxTtlMs: options.lifetime?.milliseconds, scope: named, capabilities: list)
        guard
            let decision = try? Decision.approve(
                checked, device: pairing.trust.deviceID, at: timeOfDecision, constraints: constraints,
                note: options.note)
        else { return }
        // The decision says what the screen said, whatever happened on the way here.
        guard request.allowed(by: decision) == answer.allowed else { return }
        let part = list == nil ? "" : "\(answer.ticked) of \(answer.tickable) things of "
        let prompt = PresencePrompt(
            reason: "approve \(part)“\(request.title)” on \(request.box)" + Self.words(for: scope))
        await decide(decision, for: checked, with: presence.signer(pairing.keys, prompt))
    }

    private static func words(for scope: GrantScope?) -> String {
        switch scope {
        case .once?: " for only this run"
        case .job?: " until the job ends"
        default: ""
        }
    }

    func deny(_ shown: RequestModel, note: String?) async {
        guard isStill(shown), phase == .open, shown.canDeny, link.isLive, !isExpired, let checked,
            let pairing = link.pairing, checked.digest.description == shown.digest,
            let decision = try? Decision.deny(
                checked, requestID: requestID, box: shown.box, device: pairing.trust.deviceID, at: timeOfDecision,
                note: note)
        else { return }
        await decide(decision, for: checked, with: pairing.keys.auth)
    }

    /// Never the same twice, whatever the clock does: an answer that was taken back does not count again.
    private var timeOfDecision: UnixMs {
        let now = UnixMs(link.now)
        return lastDecidedAt.map { max(now, UnixMs(rawValue: $0.rawValue + 1)) } ?? now
    }

    /// At once: a moment later the app may be in the background. Nothing said about an older answer goes
    /// before it.
    private func decide(_ decision: Decision, for checked: CheckedRequest, with signer: any MessageSigner) async {
        await first { await self.sign(decision, for: checked, with: signer) }
    }

    private func first(_ work: @escaping @MainActor () async -> Void) async {
        let task = Task.immediate { await work() }
        line = task
        await task.value
    }

    private func sign(_ decision: Decision, for checked: CheckedRequest, with signer: any MessageSigner) async {
        notice = nil
        forgetSent()
        phase = .working(decision.decision)
        let task = Task { try await decision.signed(with: signer) }
        signing = task
        let result = await task.result
        // Also when the answer goes nowhere: the owner may have shown his face.
        presence.refresh()
        // Whatever cancelled it has said what happened, and a signature that came too late is not used.
        let wasStopped = task.isCancelled
        // A prompt that came down late, after the owner began again.
        guard signing == task else { return }
        signing = nil
        guard phase == .working(decision.decision) else { return }
        switch result {
        case .failure(let error): signingFailed(error as? KeyError ?? .other("\(error)"))
        case .success(let signed):
            // The prompt takes time. What was approved must still be what is held here, and still
            // be approvable under the roster of now.
            guard !wasStopped, self.checked?.digest == checked.digest, decision.requestDigest == checked.digest,
                decision.decision != .approve || request?.canApprove == true
            else {
                phase = .open
                return
            }
            guard !isExpired else { return finish(.expired) }
            sent = Sent(
                signed: signed, decision: decision, digest: checked.digest, refusalBefore: row?.lastRefusal)
            isGiven(decision)
            await send()
        }
    }

    private func isGiven(_ decision: Decision) {
        lastDecidedAt = decision.decidedAt
        given = .now
        limit = request?.undoTime.map { .now + $0 }
        undoEnds = limit
    }

    private func signingFailed(_ error: KeyError) {
        switch error {
        case .presenceCancelled: notice = .presenceCancelled
        case .biometryChanged:
            keys.isGone = true
            notice = .biometryChanged
        default: notice = .presenceFailed
        }
        phase = .open
    }

    func sendAgain() async {
        guard case .notDelivered = phase, let sent, sent.digest == checked?.digest, !isExpired else { return }
        phase = .working(sent.verdict)
        isGiven(sent.decision)
        await first { await self.send() }
    }

    private func send() async {
        guard let sent else { return }
        isSending = true
        defer { isSending = false }
        do {
            let id = requestID
            let row = try await link.call { try await $0.decide(id, sent.signed) }
            take(row)
            // An answer that does not move the request on is no delivery.
            if case .working = phase { phase = .notDelivered(sent.verdict, .other("The hub did not take the answer.")) }
        } catch {
            guard case .working = phase else { return }
            await refused(error, sent)
        }
        surroundings.decided()
    }

    private func refused(_ failure: CallFailure, _ sent: Sent) async {
        guard let refusal = failure.refusal else {
            phase = .notDelivered(sent.verdict, failure.problem)
            return
        }
        switch refusal.code {
        case .alreadyDecided:
            answerDropped = true
            if let row = refusal.request { take(row) }
            if case .working = phase {
                phase = .loading
                await reload()
            }
        case .digestMismatch:
            startAgain()
            await reload()
        case .expired: finish(.expired)
        case .notFound: finish(.notFound)
        case .rateLimited, .deviceRevoked, .replayed:
            // Nothing is wrong with the decision itself.
            phase = .notDelivered(sent.verdict, failure.problem)
        default:
            if refusal.status >= 500 {
                phase = .notDelivered(sent.verdict, failure.problem)
            } else {
                self.sent = nil
                notice = .refused(refusal)
                phase = .open
                // Perhaps an older hub runs now, which does not know scopes or lists.
                if sent.decision.constraints?.scope != nil || sent.decision.constraints?.capabilities != nil {
                    await link.askWhatItTakes()
                    // Not only `rebuild`: after a restart of the hub there is no row to build from.
                    await reload()
                }
            }
        }
    }

    // MARK: While it does not count yet

    private var receipt: DecisionReceipt? {
        switch phase {
        case .waitingForBox(let receipt, _), .held(let receipt): receipt
        default: nil
        }
    }

    /// The decision that waits for its box or is held by it. One that did not arrive may have arrived.
    private var open: (about: DecisionRef, verdict: DecisionVerdict)? {
        guard let request, request.undoTime != nil else { return nil }
        if let receipt { return (DecisionRef(box: request.box, request: requestID, digest: receipt.digest), receipt.decision) }
        guard case .notDelivered = phase, let sent, let body = sent.signed.body else { return nil }
        return (DecisionRef(box: request.box, request: requestID, digest: DecisionRef.digest(ofBody: body)), sent.verdict)
    }

    /// After everything that is under way about this answer.
    private func next(_ work: @escaping @MainActor () async -> Void) async {
        let before = line
        let task = Task {
            await before?.value
            await work()
        }
        line = task
        await task.value
    }

    func takeBack() async {
        // Given here, or a no that is just being signed.
        guard takingBack == nil || takingBack == .failed, request?.undoTime != nil, isUnderWay,
            given != nil || phase == .working(.deny)
        else { return }
        takingBack = .sending
        surroundings.takesBack()
        await next { await self.sendTakeBack() }
    }

    private func sendTakeBack() async {
        // The answer may have come to its end while this waited.
        guard takingBack == .sending else { return }
        guard let about = open?.about, let pairing = link.pairing else { return takingBack = nil }
        let command = Command.takeBack(about, device: pairing.trust.deviceID, at: UnixMs(link.now))
        guard let signed = try? await command.signed(with: pairing.keys.auth) else { return takingBack = .failed }
        undoID = command.id
        do {
            let status = try await twice { try await $0.send(command: signed) }
            await take(status)
        } catch {
            guard undoID == command.id, takingBack != nil else { return }
            if error.refusal?.code == .notHeld {
                await noSuchAnswer(error.refusal?.request)
            } else {
                takingBack = .failed
            }
        }
        surroundings.decided()
    }

    /// A box does a command once and the hub knows one it has, so the same one may go again. A connection
    /// that slept is often noticed only by the first call.
    private func twice<T: Sendable>(
        _ work: @escaping @Sendable (any HubAPI) async throws -> T
    ) async throws(CallFailure) -> T {
        do { return try await link.call(work) } catch {
            guard error.refusal == nil, !error.isMoot else { throw error }
        }
        try? await Task.sleep(for: link.pace.gather)
        return try await link.call(work)
    }

    private func take(_ status: CommandStatus) async {
        guard status.id == undoID, takingBack != nil else { return }
        guard status.state != .queued else { return takingBack = .waitingForBox }
        // That was the last word about the command. What became of the request says the request.
        undoID = nil
        if status.state == .expired { takingBack = .tooLate }
        let given = given
        await reload()
        guard self.given == given, takingBack == .sending || takingBack == .waitingForBox else { return }
        // Applied, and the request did not come yet: it will. Refused: the answer stands as `phase` says.
        takingBack = status.state == .applied ? .waitingForBox : .failed
    }

    /// The hub has no such answer, neither on its way nor at the box: what it says of the request now counts.
    private func noSuchAnswer(_ row: HubRequest?) async {
        phase = .loading
        if let row { take(row) }
        if phase == .loading { await reload() }
        if phase == .loading { (phase, takingBack) = (.unavailable(.other("The hub did not say what became of it.")), .failed) }
    }

    /// A command of this device moved on.
    func commandChanged(_ id: String) async {
        if id == undoID, takingBack == .waitingForBox { await askForTakeBack() }
    }

    private func askForTakeBack() async {
        guard let id = undoID, let status = try? await link.call({ try await $0.commandStatus(id) }), status.state != .queued
        else { return }
        await take(status)
    }

    func hold(for duration: Duration) async {
        await next { await self.sendHold(duration) }
    }

    private func sendHold(_ duration: Duration) async {
        guard takingBack == nil, let open, open.verdict == .deny, let given, let pairing = link.pairing else { return }
        let command = Command.hold(open.about, for: duration, device: pairing.trust.deviceID, at: UnixMs(link.now))
        guard let signed = try? await command.signed(with: pairing.keys.auth),
            let status = try? await twice({ try await $0.send(command: signed) }), self.given == given,
            status.state == .applied || status.state == .queued
        else { return }
        limit = given + duration
        // Not at the box, it lies beside the denial, and the box gets both at once. Else the box says how
        // long it keeps it now.
        if case .held = phase { await reload() } else { undoEnds = limit }
    }

    func denyAgain(note: String?) async -> SecondDenial {
        var result = SecondDenial.failed
        await next { result = await self.sendDenialAgain(note) }
        return result
    }

    private func sendDenialAgain(_ note: String?) async -> SecondDenial {
        guard let open, open.verdict == .deny, takingBack == nil else {
            if case .decidedHere = phase { return .tooLate }
            return .failed
        }
        guard let request, let checked, let pairing = link.pairing,
            let decision = try? Decision.deny(
                checked, requestID: requestID, box: request.box, device: pairing.trust.deviceID, at: timeOfDecision,
                note: note),
            let signed = try? await decision.signed(with: pairing.keys.auth)
        else { return .failed }
        let before = (sent, given, limit, undoEnds)
        sent = Sent(signed: signed, decision: decision, digest: checked.digest, refusalBefore: row?.lastRefusal)
        isGiven(decision)
        do {
            let row = try await link.call { [requestID] in try await $0.decide(requestID, signed) }
            take(row)
            return receipt?.digest == DecisionRef.digest(ofBody: signed.body ?? Data()) ? .taken : .failed
        } catch {
            // Of two that did not arrive "Send again" sends the one with the note.
            if case .notDelivered = phase { return .failed }
            (sent, given, limit, undoEnds) = before
            guard let refusal = error.refusal else { return .failed }
            if let row = refusal.request { take(row) } else { await reload() }
            return refusal.code == .alreadyDecided || refusal.code == .expired ? .tooLate : .failed
        }
    }

    /// The pairing is gone: nothing is signed or sent any more.
    func abandon() {
        for task in [settling, expiry] { task?.cancel() }
        request = nil
        checked = nil
        row = nil
        finish(.unavailable(.other("This device is not paired.")))
    }
}

/// Whether the decide key can still sign. One per pairing, seen by the session and every request.
@MainActor
@Observable
final class DecideKeyState {
    var isGone = false
}

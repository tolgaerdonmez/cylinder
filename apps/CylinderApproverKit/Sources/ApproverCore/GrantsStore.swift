import ApprovalProtocol
import Foundation
import HubClient
import Observation

@MainActor
@Observable
final class GrantsStore: GrantsProviding {
    /// Where ending a grant from here stands.
    private struct Ending {
        var state: GrantEnding
        /// Sent again unchanged when it could not be delivered.
        var command: SignedObject?
        var commandID: String?
        /// The grant as it was, to show it after the hub has dropped it from the active ones.
        let grant: HubGrant
    }

    private(set) var grants: [GrantModel] = []
    private(set) var counts = TierCounts()
    private var progress = ListProgress()

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private(set) var rows: [HubGrant] = []
    @ObservationIgnored private var endings: [GrantRef: Ending] = [:]
    @ObservationIgnored private lazy var refresher = Refresher { [weak self] in await self?.load() }
    @ObservationIgnored var boxLastSeen: (String) -> Date? = { _ in nil }
    @ObservationIgnored var onLoaded: () -> Void = {}

    init(_ link: HubLink) { self.link = link }

    var state: ListState { progress.state(link) }
    var asOf: Date? { progress.asOf }

    func refresh() async {
        endings = endings.filter { ![.ended, .alreadyEnded].contains($1.state) }
        await refresher.run()
    }

    /// Something changed. What was ended here stays on screen.
    func refreshSoon() { refresher.runSoon(after: link.pace.gather) }

    private func load() async {
        do {
            await checkCommands()
            var counts = TierCounts()
            let first = try await link.call { try await $0.grants(GrantQuery(limit: 200)) }
            counts = first.counts
            var rows = first.grants
            if let next = first.nextBefore {
                rows += try await link.pages { api, before in
                    let page = try await api.grants(GrantQuery(before: before ?? next, limit: 200))
                    return (page.grants, page.nextBefore)
                }
            }
            self.counts = counts
            show(rows)
            progress.loaded(at: link.now)
            onLoaded()
        } catch {
            progress.failed(error)
        }
    }

    func restore(_ rows: [HubGrant], counts: TierCounts, asOf: Date?) {
        self.counts = counts
        progress.asOf = asOf
        show(rows)
    }

    func clear() {
        progress = ListProgress()
        counts = TierCounts()
        endings = [:]
        show([])
    }

    private func show(_ rows: [HubGrant]) {
        self.rows = rows
        rebuild()
    }

    func rebuild() {
        var byRef: [GrantRef: HubGrant] = [:]
        for row in rows where row.state == .active { byRef[row.ref] = row }
        for (ref, ending) in endings where byRef[ref] == nil {
            // It is over, whoever ended it. Only an end from here stays on screen.
            switch ending.state {
            case .ended, .alreadyEnded: byRef[ref] = ending.grant
            case .sending, .failed, .waitingForBox: break
            default: endings[ref] = nil
            }
        }
        let models = byRef.values.map(model).sorted { Self.order($0) < Self.order($1) }
        if models != grants { grants = models }
    }

    private static func order(_ grant: GrantModel) -> (Int, Double, String, String) {
        let tier = grant.tier == .strong ? 0 : grant.tier == .word ? 1 : grant.tier == .auto ? 2 : 0
        return (tier, -grant.createdAt.timeIntervalSince1970, grant.id.box, grant.id.id)
    }

    private func model(_ grant: HubGrant) -> GrantModel {
        let clean = PlainLine.clean
        var ending = endings[grant.ref]?.state
        if ending == nil, grant.ending { ending = .waitingForBox(lastSeen: boxLastSeen(grant.box)) }
        return GrantModel(
            id: grant.ref, state: ending == .ended || ending == .alreadyEnded ? .ended : grant.state,
            tier: grant.tier, title: clean(grant.title), summary: clean(grant.summary),
            explanation: grant.explanation.map(AgentExplanation.init), claimedJob: grant.job.map(AgentText.init),
            claimedHarness: grant.harness.map(AgentText.init), requester: grant.requester,
            profile: grant.profile.map(clean), repos: grant.repos.map(clean), mode: clean(grant.mode),
            capabilities: grant.capabilities.map(Self.cleaned),
            decidedBy: grant.decidedBy, deviceName: link.deviceName(grant.device),
            parent: grant.parentGrant.map { GrantRef(box: grant.box, id: $0) },
            children: grant.children.map { GrantRef(box: grant.box, id: $0) }, createdAt: grant.createdAt.date,
            lastUsedAt: grant.lastUsedAt?.date, idleExpiresAt: grant.idleExpiresAt?.date,
            maxExpiresAt: grant.maxExpiresAt?.date, ending: ending, reportedAt: grant.reportedAt.date,
            scope: grant.scope, command: grant.command.map(AgentCommand.init),
            startedAt: grant.issuedAt?.date, decidedAt: grant.decidedAt?.date,
            refused: (grant.refused ?? []).map(Self.cleaned))
    }

    /// The hub's lists are not signed.
    private static func cleaned(_ one: RequestedCapability) -> RequestedCapability {
        let clean = PlainLine.clean
        return RequestedCapability(
            capability: clean(one.capability), text: clean(one.text), verdict: one.verdict,
            labels: one.labels.map(clean), access: one.access, severity: one.severity)
    }

    // MARK: Ending

    func end(_ grant: GrantRef) async {
        guard link.isLive, let pairing = link.pairing, let row = rows.first(where: { $0.ref == grant }) else { return }
        switch endings[grant]?.state {
        case nil, .refused, .expired, .failed: break
        default: return
        }
        // The same command again after a failure: a box applies a command once.
        var command: SignedObject?
        if case .failed = endings[grant]?.state { command = endings[grant]?.command }
        let commandID = command == nil ? nil : endings[grant]?.commandID
        set(Ending(state: .sending, command: command, commandID: commandID, grant: row), of: grant)
        if command == nil {
            let time = UnixMs(link.now)
            let body = Command.endGrant(
                grant, device: pairing.trust.deviceID, at: time,
                expiresAt: UnixMs(rawValue: time.rawValue + Command.longestLifeMs))
            do {
                command = try await body.signed(with: pairing.keys.auth)
                endings[grant]?.command = command
                endings[grant]?.commandID = body.id
            } catch {
                return set(.failed(.other("This device could not sign (\(error)).")), of: grant)
            }
        }
        guard let command else { return }
        do {
            let status = try await link.call { try await $0.send(command: command) }
            take(status, for: grant)
        } catch {
            guard !error.isMoot else { return }
            if error.refusal?.code == .expired { return set(.expired, of: grant) }
            if error.refusal?.code == .replayed || error.refusal == nil {
                return set(.failed(error.problem), of: grant)
            }
            // The hub will not take this command. The next try makes a new one.
            endings[grant]?.command = nil
            set(.failed(error.problem), of: grant)
        }
        refreshSoon()
    }

    /// A command of this device moved on.
    func commandChanged(_ id: String) async {
        guard let grant = endings.first(where: { $1.commandID == id })?.key,
            let status = try? await link.call({ try await $0.commandStatus(id) })
        else { return }
        take(status, for: grant)
        refreshSoon()
    }

    /// After a gap in the event stream.
    private func checkCommands() async {
        for (grant, ending) in endings {
            guard case .waitingForBox = ending.state, let id = ending.commandID,
                let status = try? await link.call({ try await $0.commandStatus(id) })
            else { continue }
            take(status, for: grant)
        }
    }

    private func take(_ status: CommandStatus, for grant: GrantRef) {
        guard endings[grant]?.commandID == status.id else {
            return set(.failed(.other("The hub answered about another command.")), of: grant)
        }
        switch status.state {
        case .applied: set(.ended, of: grant)
        case .alreadyEnded: set(.alreadyEnded, of: grant)
        case .queued: set(.waitingForBox(lastSeen: boxLastSeen(grant.box)), of: grant)
        case .refused:
            let reason = PlainLine.clean(status.message ?? "")
            set(.refused(reason: reason.isEmpty ? "\(PlainLine.clean(grant.box)) gave no reason." : reason), of: grant)
        case .expired: set(.expired, of: grant)
        default: set(.failed(.appTooOld), of: grant)
        }
    }

    private func set(_ state: GrantEnding, of grant: GrantRef) {
        endings[grant]?.state = state
        rebuild()
    }

    private func set(_ ending: Ending, of grant: GrantRef) {
        endings[grant] = ending
        rebuild()
    }
}

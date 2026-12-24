// The object an app holds: starts and ends the pairing, follows the hub, and tells the stores what
// changed.
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Observation

enum SessionsImplementation {
    @MainActor
    static func live(_ configuration: SessionConfiguration) -> any SessionProviding {
        Session(configuration, pace: Pace())
    }
}

@MainActor
@Observable
final class Session: SessionProviding {
    private(set) var phase: SessionPhase = .starting
    private(set) var phoneAccess: PhoneAccess = .unknown

    @ObservationIgnored let link: HubLink
    @ObservationIgnored let pendingStore: PendingStore
    @ObservationIgnored let grantsStore: GrantsStore
    @ObservationIgnored let activityStore: ActivityStore
    @ObservationIgnored let rosterStore: RosterStore
    @ObservationIgnored let pairingFlow: PairingFlow
    @ObservationIgnored let notificationModel: NotificationCenterModel
    @ObservationIgnored let pushRegistrar: PushRegistrar
    @ObservationIgnored private let cache: SnapshotCache
    private let decideKey = DecideKeyState()
    @ObservationIgnored let rememberedPresence: RememberedPresence

    /// A request is followed as long as a screen holds it, or until its answer arrived.
    @ObservationIgnored private let decisions = NSMapTable<NSString, DecisionFlow>.strongToWeakObjects()
    @ObservationIgnored private var underWay: [String: DecisionFlow] = [:]

    @ObservationIgnored private var starting: Task<Void, Never>?
    @ObservationIgnored private var following: Task<Void, Never>?
    @ObservationIgnored private var lost: (problem: HubProblem, since: Date)?
    @ObservationIgnored private var complaining: Task<Void, Never>?
    @ObservationIgnored private var watchingPhoneAccess: Task<Void, Never>?
    @ObservationIgnored private var saving: Task<Void, Never>?
    /// Those who wait for `reconnect` to have a result.
    @ObservationIgnored private var waiters: [CheckedContinuation<Void, Never>] = []

    var connection: Connection { link.connection }
    var mustPairAgainToApprove: Bool { decideKey.isGone }
    var pairing: any PairingProviding { pairingFlow }
    var pending: any PendingProviding { pendingStore }
    var grants: any GrantsProviding { grantsStore }
    var activity: any ActivityProviding { activityStore }
    var roster: any RosterProviding { rosterStore }
    var notifications: any NotificationsProviding { notificationModel }
    var push: any PushProviding { pushRegistrar }
    var presence: any PresenceProviding { rememberedPresence }

    var menuBar: MenuBarState {
        MenuBarState(
            pending: pendingStore.pendingCount, hasDangerous: pendingStore.requests.contains(where: \.isDangerous))
    }
    var badge: Int { pendingStore.decidableCount }

    init(_ configuration: SessionConfiguration, pace: Pace) {
        link = HubLink(configuration, pace: pace)
        rememberedPresence = RememberedPresence(configuration.lockWatch, now: configuration.now)
        cache = SnapshotCache(directory: configuration.cacheDirectory)
        pendingStore = PendingStore(link)
        grantsStore = GrantsStore(link)
        activityStore = ActivityStore(link)
        rosterStore = RosterStore(link)
        pairingFlow = PairingFlow(link)
        pushRegistrar = PushRegistrar(link)
        notificationModel = NotificationCenterModel(configuration, cache: cache)
        connectStores()
    }

    private func connectStores() {
        let roster = rosterStore
        link.onRemovalReported = { [weak self] in self?.removalReported() }
        pendingStore.refreshRoster = { await roster.refresh() }
        pendingStore.onLoaded = { [weak self] in self?.pendingLoaded() }
        grantsStore.boxLastSeen = { roster.lastSeen($0) }
        grantsStore.onLoaded = { [weak self] in self?.saveSoon() }
        activityStore.onLoaded = { [weak self] in self?.saveSoon() }
        rosterStore.onLoaded = { [weak self] in self?.saveSoon() }
        rosterStore.onDismissed = { [weak self] in
            self?.updateNotifications()
            self?.saveSoon()
        }
        rosterStore.onNewRoster = { [weak self] _ in await self?.rosterChanged() }
        pairingFlow.isUnpaired = { [weak self] in
            if case .unpaired = self?.phase { true } else { false }
        }
        pairingFlow.onPaired = { [weak self] (keys, trust) async throws(KeyError) in
            try await self?.paired(keys, trust)
        }
    }

    // MARK: The pairing

    func start() async {
        if let starting { return await starting.value }
        switch phase {
        case .starting, .keysUnavailable: break
        default: return
        }
        let task = Task { await load() }
        starting = task
        await task.value
        starting = nil
    }

    private func load() async {
        do {
            guard let pairing = try await link.configuration.keyStore.load() else {
                cache.wipe()
                phase = .unpaired(.fresh)
                return
            }
            use(pairing)
        } catch {
            // Only these two say that the pairing is lost. Anything else may work later.
            switch error {
            case .itemUnreadable, .notAllowedInThisBuild: phase = .unpaired(.keysUnreadable)
            case .itemMissing: phase = .unpaired(.fresh)
            default: phase = .keysUnavailable(error)
            }
        }
    }

    private func paired(_ keys: any DeviceKeys, _ trust: PairingTrust) async throws(KeyError) {
        try await link.configuration.keyStore.save(keys, trust: trust)
        cache.wipe()
        use(StoredPairing(keys: keys, trust: trust))
    }

    private func use(_ pairing: StoredPairing) {
        guard link.adopt(pairing) else {
            phase = .unpaired(.keysUnreadable)
            return
        }
        decideKey.isGone = false
        rememberedPresence.use(pairing.keys)
        restore()
        updateThisDevice()
        connect()
    }

    private func updateThisDevice() {
        guard let pairing = link.pairing else { return }
        let entry = link.me
        phase = .paired(
            ThisDevice(
                id: pairing.trust.deviceID, name: entry?.name ?? pairing.trust.deviceName,
                keyFingerprint: pairing.keys.publicKeys.auth.fingerprint ?? "",
                presence: entry?.presence ?? pairing.keys.presence, tiers: entry?.tiers ?? [],
                hubAddress: link.endpoint?.description ?? "",
                ownerKeyFingerprint: pairing.trust.ownerKey.fingerprint ?? ""))
    }

    private func rosterChanged() async {
        // The owner's own signature says that this device is out. A hub's word alone would not do.
        if let id = link.deviceID, link.roster?.roster.device(id: id) == nil {
            // A new task, because this one belongs to what is about to be stopped.
            Task { await end(.removedByOwner) }
            return
        }
        updateThisDevice()
        rebuild()
        updateNotifications()
        if let endpoint = link.endpoint, endpoint != followed, link.isForeground { connect() }
    }

    private func rebuild() {
        rosterStore.rebuild()
        pendingStore.rebuild()
        grantsStore.rebuild()
        activityStore.rebuild()
        for decision in openDecisions { decision.rebuild() }
    }

    func unpair() async {
        guard let pairing = link.pairing else { return }
        let toldHub = (try? await link.call { try await $0.removeThisDevice() }) != nil
        await end(
            toldHub
                ? .unpairedHere
                : .unpairedHereOnly(removeCommand: "cy device remove \(Self.shellWord(pairing.trust.deviceName))"))
    }

    func forgetPairing() async {
        guard link.connection.saysDeviceWasRemoved else { return }
        await end(.removedByOwner)
    }

    /// Deletes everything of this pairing.
    private func end(_ reason: UnpairedReason) async {
        guard link.pairing != nil else { return }
        disconnect()
        saving?.cancel()
        rememberedPresence.use(nil)
        link.forget()
        for decision in openDecisions { decision.abandon() }
        underWay = [:]
        pendingStore.clear()
        grantsStore.clear()
        activityStore.clear()
        rosterStore.clear()
        pushRegistrar.clear()
        notificationModel.clear()
        await pairingFlow.cancel()
        decideKey.isGone = false
        do {
            try await link.configuration.keyStore.wipe()
            phase = .unpaired(reason)
        } catch {
            // The keys are still there. Saying "unpaired" would be wrong.
            phase = .keysUnavailable(error)
        }
    }

    /// A name as one word of a shell command the owner copies.
    static func shellWord(_ name: String) -> String {
        let plain =
            !name.isEmpty && !name.hasPrefix("-")
            && name.utf8.allSatisfy {
                (0x30...0x39).contains($0) || (0x41...0x5A).contains($0) || (0x61...0x7A).contains($0)
                    || [0x2D, 0x2E, 0x5F].contains($0)
            }
        let quoted = "'" + name.replacingOccurrences(of: "'", with: "'\\''") + "'"
        return plain ? name : name.hasPrefix("-") ? "-- \(quoted)" : quoted
    }

    // MARK: The connection

    func setForeground(_ isForeground: Bool) {
        guard isForeground != link.isForeground else { return }
        link.isForeground = isForeground
        rememberedPresence.foregroundChanged(isForeground)
        for decision in openDecisions { decision.foregroundChanged() }
        if isForeground {
            connect()
        } else {
            disconnect()
            link.connection = .connecting
            save()
        }
    }

    func reconnect() async {
        guard link.pairing != nil, link.isForeground else { return }
        link.useFirstAddress()
        connect()
        await withCheckedContinuation { waiters.append($0) }
    }

    /// The address the event stream runs on.
    @ObservationIgnored private var followed: HubEndpoint?

    private func connect() {
        disconnect()
        guard link.pairing != nil, link.isForeground else { return }
        link.connection = .connecting
        following = Task { [weak self] in await self?.follow() }
    }

    private func disconnect() {
        following?.cancel()
        following = nil
        followed = nil
        complaining?.cancel()
        complaining = nil
        lost = nil
        watchingPhoneAccess?.cancel()
        watchingPhoneAccess = nil
        phoneAccess = .unknown
        settled()
    }

    private func settled() {
        for waiter in waiters { waiter.resume() }
        waiters = []
    }

    /// Follows the hub until the task is cancelled or trying again cannot help. Each round takes one
    /// address: a summary, whose number is the place to follow from, then the event stream.
    private func follow() async {
        var failures = 0
        while !Task.isCancelled, let endpoint = link.endpoint {
            followed = endpoint
            do {
                let summary = try await link.call { try await $0.summary(since: nil, waitSeconds: nil) }
                guard !Task.isCancelled else { return }
                refreshAll()
                guard let api = link.api else { return }
                for await update in api.updates(after: summary.seq) {
                    guard !Task.isCancelled else { return }
                    guard follow(update, &failures, at: endpoint) else { break }
                }
            } catch {
                guard !Task.isCancelled, !error.isMoot else { return }
                isLost(error.problem)
            }
            guard !Task.isCancelled, !cannotHelp else { return }
            link.useNextAddress()
            updateThisDevice()
            try? await Task.sleep(for: link.pace.retry(failures), clock: .continuous)
            failures += 1
        }
    }

    /// `false`: this stream is over, or another address may work better.
    private func follow(_ update: HubUpdate, _ failures: inout Int, at endpoint: HubEndpoint) -> Bool {
        switch update {
        case .connected:
            failures = 0
            isConnected()
        case .change(let change): changed(change)
        case .reset:
            for decision in openDecisions { decision.forgetOrder() }
            refreshAll()
        case .disconnected(let error, let retryIn):
            let failure = link.failure(error, at: endpoint)
            if failure.problem == .deviceRevoked {
                removalReported()
                return false
            }
            isLost(failure.problem)
            return retryIn != nil && !link.hasOtherAddresses
        }
        return true
    }

    /// The hub answered, and asking again gives the same answer.
    private var cannotHelp: Bool {
        switch lost?.problem ?? problem {
        case .clockWrong?, .appTooOld?, .deviceRevoked?: true
        default: false
        }
    }

    private var problem: HubProblem? {
        if case .unavailable(let problem, _) = link.connection { problem } else { nil }
    }

    private func isConnected() {
        let wasLost = lost != nil
        complaining?.cancel()
        complaining = nil
        lost = nil
        link.connection = .live
        settled()
        for decision in openDecisions { Task { await decision.reload() } }
        // What this stream missed comes by itself. Another stream may have missed a command.
        if wasLost { grantsStore.refreshSoon() }
        Task { await pushRegistrar.check() }
        watchPhoneAccess()
    }

    /// Most breaks are short, so the app says nothing in the first seconds. Approving in that time
    /// ends in "not delivered" at worst.
    private func isLost(_ problem: HubProblem) {
        lost = (problem, lost?.since ?? link.now)
        if case .unavailable = link.connection { return complain() }
        switch problem {
        case .clockWrong, .appTooOld, .deviceRevoked: return complain()
        default: break
        }
        guard complaining == nil else { return }
        complaining = Task { [weak self, grace = link.pace.grace] in
            guard (try? await Task.sleep(for: grace, clock: .continuous)) != nil else { return }
            self?.complain()
        }
    }

    private func complain() {
        guard let lost else { return }
        complaining = nil
        phoneAccess = .unknown
        link.connection = .unavailable(lost.problem, since: lost.since)
        settled()
    }

    /// Any program on the hub's address can say this. Nothing is deleted before the owner agrees.
    private func removalReported() {
        guard link.pairing != nil, !link.connection.saysDeviceWasRemoved else { return }
        following?.cancel()
        isLost(.deviceRevoked)
    }

    // MARK: Changes

    private func refreshAll() {
        Task {
            // The roster first: the requests are checked against it.
            await rosterStore.refresh()
            async let pending: Void = pendingStore.refresh()
            async let grants: Void = grantsStore.refresh()
            async let activity: Void = activityStore.refresh()
            _ = await (pending, grants, activity)
        }
        for decision in openDecisions { Task { await decision.reload() } }
    }

    private func changed(_ change: HubChange) {
        switch change.topic {
        case .request:
            pendingStore.refreshSoon()
            if let id = change.id, let decision = openDecisions.first(where: { $0.requestID == id }) {
                Task { await decision.reload() }
            }
        case .grant: grantsStore.refreshSoon()
        case .command:
            if let id = change.id {
                Task { await grantsStore.commandChanged(id) }
                for decision in openDecisions { Task { await decision.commandChanged(id) } }
            }
        case .activity: activityStore.refreshSoon()
        case .roster: rosterStore.refreshSoon()
        case .box: rosterStore.refreshReportsSoon()
        default: break
        }
    }

    private func pendingLoaded() {
        updateNotifications()
        if let summary = pendingStore.summary { cache.save(WidgetSnapshot(summary, at: link.now)) }
        saveSoon()
    }

    private func updateNotifications() {
        guard link.pairing != nil, pendingStore.asOf != nil else { return }
        notificationModel.update(requests: pendingStore.requests, notices: rosterStore.notices, badge: badge)
    }

    // MARK: Requests

    private var openDecisions: [DecisionFlow] { decisions.objectEnumerator()?.allObjects as? [DecisionFlow] ?? [] }

    func decision(for requestID: String) -> any DecisionProviding {
        if let known = decisions.object(forKey: requestID as NSString) { return known }
        let roster = rosterStore
        let decision = DecisionFlow(
            requestID, link: link, keys: decideKey, presence: rememberedPresence,
            DecisionFlow.Surroundings(
                refreshRoster: { await roster.refresh() }, boxLastSeen: { roster.lastSeen($0) },
                keep: { [weak self] decision, isUnderWay in
                    self?.underWay[decision.requestID] = isUnderWay ? decision : nil
                },
                decided: { [weak self] in
                    self?.pendingStore.refreshSoon()
                    self?.grantsStore.refreshSoon()
                },
                takesBack: { [weak self] in self?.notificationModel.takesBack(requestID) }))
        decisions.setObject(decision, forKey: requestID as NSString)
        // The list has the signed bytes already.
        if let row = pendingStore.rows.first(where: { $0.id == requestID }) { decision.take(row) }
        Task { await decision.reload() }
        return decision
    }

    func open(_ url: URL) async -> LaunchRoute? {
        guard let link = ApproverLink.parse(url) else { return nil }
        if phase == .starting { await start() }
        switch link {
        case .request(let id): return .request(id: id)
        case .pending: return .pending
        case .pair(let text):
            guard case .unpaired = phase else { return .alreadyPaired }
            await pairingFlow.open(link: text, source: .openedByAnotherProgram)
            return .pairing
        }
    }

    // MARK: Background

    func refreshInBackground() async -> Bool {
        if phase == .starting { await start() }
        if case .keysUnavailable = phase { await start() }
        guard link.pairing != nil else { return false }
        await rosterStore.refresh()
        await pendingStore.refresh()
        save()
        await notificationModel.delivered()
        return pendingStore.isLoaded
    }

    func backgroundWait() async -> URLRequest? {
        guard let api = link.api, case .https? = link.endpoint, let summary = pendingStore.summary else { return nil }
        let until = UnixMs(link.now.addingTimeInterval(3600))
        return try? await api.backgroundSummaryRequest(since: summary.seq, waitSeconds: 300, validUntil: until)
    }

    // MARK: The phone's way to this Mac

    /// A Mac that is awake but off the tailnet looks fine from itself. So it calls its own hub the way
    /// the phone does.
    private func watchPhoneAccess() {
        guard link.configuration.platform == .macos, watchingPhoneAccess == nil else { return }
        watchingPhoneAccess = Task { [weak self] in
            while !Task.isCancelled, let self {
                await self.checkPhoneAccess()
                try? await Task.sleep(for: self.link.pace.phoneAccess, clock: .continuous)
            }
        }
    }

    private func checkPhoneAccess() async {
        switch link.endpoint {
        case .loopback, .unixSocket: break
        default:
            phoneAccess = .unknown
            return
        }
        let addresses = link.remoteAddresses
        guard !addresses.isEmpty, let own = try? await link.call({ try await $0.info() }) else {
            phoneAccess = .unknown
            return
        }
        var found = await phoneAccess(to: addresses, own)
        if case .unreachable = found {
            // Once is not enough: right after waking up nothing answers yet.
            try? await Task.sleep(for: link.pace.phoneAccessAgain, clock: .continuous)
            found = await phoneAccess(to: addresses, own)
        }
        if !Task.isCancelled { phoneAccess = found }
    }

    private func phoneAccess(to addresses: [HubEndpoint], _ own: HubInfo) async -> PhoneAccess {
        var problem: HubProblem?
        for address in addresses {
            do {
                let info = try await link.client(address, identity: nil).info()
                if info.hubId == own.hubId { return .reachable }
                problem = problem ?? .other("Another hub answers at \(address).")
            } catch {
                problem = problem ?? link.failure(error, at: address).problem
            }
        }
        return problem.map(PhoneAccess.unreachable) ?? .unknown
    }

    // MARK: Cache

    private func restore() {
        guard let id = link.deviceID else { return }
        guard let snapshot = cache.load(for: id) else {
            rosterStore.rebuild()
            return
        }
        rosterStore.restore(
            boxes: snapshot.boxes, devices: snapshot.devices,
            notices: snapshot.notices.map {
                DeviceNotice(
                    id: PlainLine.clean($0.id), change: $0.isAdded ? .added : .removed,
                    deviceName: PlainLine.clean($0.name), platform: $0.platform, at: $0.at.date)
            }, asOf: snapshot.rosterAsOf?.date)
        pendingStore.restore(
            snapshot.requests, summary: snapshot.summary, lastAskedAt: snapshot.lastAskedAt?.date,
            asOf: snapshot.requestsAsOf?.date)
        grantsStore.restore(snapshot.grants, counts: snapshot.grantCounts, asOf: snapshot.grantsAsOf?.date)
        activityStore.restore(snapshot.activity, days: snapshot.days, asOf: snapshot.activityAsOf?.date)
    }

    private func saveSoon() {
        guard saving == nil else { return }
        saving = Task { [weak self, pause = link.pace.gatherReports] in
            try? await Task.sleep(for: pause)
            self?.saving = nil
            if !Task.isCancelled { self?.save() }
        }
    }

    func save() {
        guard let id = link.deviceID else { return }
        var snapshot = Snapshot(device: id)
        snapshot.requests = pendingStore.rows
        snapshot.requestsAsOf = pendingStore.asOf.map(UnixMs.init)
        snapshot.summary = pendingStore.summary
        snapshot.lastAskedAt = pendingStore.lastAskedAt.map(UnixMs.init)
        snapshot.grants = grantsStore.rows
        snapshot.grantCounts = grantsStore.counts
        snapshot.grantsAsOf = grantsStore.asOf.map(UnixMs.init)
        if activityStore.isDefaultView {
            snapshot.activity = Array(activityStore.items.prefix(100))
            snapshot.days = activityStore.days
            snapshot.activityAsOf = activityStore.asOf.map(UnixMs.init)
        }
        snapshot.boxes = rosterStore.boxStatus
        snapshot.devices = rosterStore.deviceStatus
        snapshot.rosterAsOf = rosterStore.asOf.map(UnixMs.init)
        snapshot.notices = rosterStore.notices.map {
            .init(
                id: $0.id, isAdded: $0.change == .added, name: $0.deviceName, platform: $0.platform, at: UnixMs($0.at))
        }
        cache.save(snapshot)
    }
}

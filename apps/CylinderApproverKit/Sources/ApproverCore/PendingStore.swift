import ApprovalProtocol
import Foundation
import HubClient
import Observation

@MainActor
@Observable
final class PendingStore: PendingProviding {
    private(set) var requests: [RequestModel] = []
    private(set) var lastAskedAt: Date?
    /// The hub's counts. The badge and the widget use them and never count rows.
    private(set) var summary: HubSummary?
    private var progress = ListProgress()
    /// Put off, with the digest of what was put off.
    private var later: [(id: String, digest: String)] = []

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private(set) var rows: [HubRequest] = []
    @ObservationIgnored private lazy var refresher = Refresher { [weak self] in await self?.load() }
    @ObservationIgnored private var expiry: Task<Void, Never>?
    /// Fetches the roster when a request looks as if it was signed under a newer one.
    @ObservationIgnored var refreshRoster: () async -> Void = {}
    /// Called after an answer of the hub, not after reading the cache.
    @ObservationIgnored var onLoaded: () -> Void = {}

    @ObservationIgnored private let past: EarlierRequests

    init(_ link: HubLink) {
        self.link = link
        past = EarlierRequests(link)
    }

    var earlier: [EarlierRequestModel] { past.requests }

    var state: ListState { progress.state(link) }
    var asOf: Date? { progress.asOf }
    /// The last call worked.
    var isLoaded: Bool { progress.asOf != nil && progress.failure == nil }

    func refresh() async { await refresher.run() }
    func refreshSoon() { refresher.runSoon(after: link.pace.gather) }

    private func load() async {
        do {
            let summary = try await link.call { try await $0.summary(since: nil, waitSeconds: nil) }
            let rows = try await link.pages { api, before in
                let page = try await api.requests(RequestQuery(includeSigned: true, before: before, limit: 200))
                return (page.requests, page.nextBefore)
            }
            // `pending` also lists what was decided and waits for its box.
            let waiting = rows.filter { $0.state == .pending }
            var asked = waiting.map(\.createdAt).max()
            if asked == nil {
                let past = try await link.call { try await $0.requests(RequestQuery(state: .all, limit: 20)) }
                asked = past.requests.map(\.createdAt).max()
            }
            if waiting.contains(where: { Verifier.check($0, link)?.mayNeedNewerRoster ?? false }) {
                await refreshRoster()
            }
            guard link.pairing != nil else { return }
            self.summary = summary
            lastAskedAt = asked?.date
            show(waiting)
            progress.loaded(at: link.now)
            onLoaded()
            past.waiting(Set(rows.map(\.id)))
        } catch {
            progress.failed(error)
        }
    }

    /// From the cache. The rows are checked like fresh ones.
    func restore(_ rows: [HubRequest], summary: HubSummary?, lastAskedAt: Date?, asOf: Date?) {
        self.summary = summary
        self.lastAskedAt = lastAskedAt
        progress.asOf = asOf
        show(rows)
    }

    func clear() {
        expiry?.cancel()
        progress = ListProgress()
        summary = nil
        lastAskedAt = nil
        later = []
        rows = []
        requests = []
        past.clear()
    }

    private func show(_ rows: [HubRequest]) {
        self.rows = rows
        rebuild()
    }

    /// Checks every row again, for a new roster or because time went by.
    func rebuild() {
        let now = link.now
        var byID: [String: RequestModel] = [:]
        for row in rows {
            guard let checked = Verifier.check(row, link) else { continue }
            let model = RequestModel(checked, row: row, link: link)
            if (model.expiresAt ?? row.expiresAt.date) <= now { continue }
            // Two rows with one id: a forged one does not hide the good one.
            if byID[row.id] == nil || (byID[row.id]?.failure != nil && model.failure == nil) { byID[row.id] = model }
        }
        let sorted = byID.values.sorted { Self.order($0) < Self.order($1) }
        if sorted != requests { requests = sorted }
        past.rebuild()
        later.removeAll { put in byID[put.id]?.digest != put.digest }
        watchExpiry()
    }

    /// What waits for the owner alone, then what an orchestrator may decide too, there again the
    /// dangerous ones first.
    private static func order(_ request: RequestModel) -> (Int, Date, String) {
        let rank = !request.isDangerous ? 2 : request.content?.tier == .word ? 1 : 0
        return (rank, request.expiresAt ?? .distantFuture, request.id)
    }

    private func watchExpiry() {
        expiry?.cancel()
        guard let next = requests.compactMap(\.expiresAt).min() else { return }
        let wait = max(0.05, next.timeIntervalSince(link.now))
        expiry = Task { [weak self] in
            // This clock runs on while the device sleeps.
            guard (try? await Task.sleep(for: .seconds(min(wait, 86_400)), clock: .continuous)) != nil else { return }
            self?.rebuild()
            if self?.link.isLive == true { await self?.refresh() }
        }
    }

    // MARK: One by one

    var postponed: [String] { later.map(\.id) }

    var queue: [RequestModel] {
        let mine = requests.filter(\.canDeny)
        let put = later.compactMap { put in mine.first { $0.id == put.id } }
        return mine.filter { request in !later.contains { $0.id == request.id } } + put
    }

    func postpone(_ requestID: String) {
        guard let request = requests.first(where: { $0.id == requestID }) else { return }
        later.removeAll { $0.id == requestID }
        later.append((requestID, request.digest))
    }

    func bringBack(_ requestID: String) { later.removeAll { $0.id == requestID } }

    // MARK: Counts

    /// What waits for the owner on any device.
    var pendingCount: Int { summary?.pending ?? 0 }

    /// What waits and this device may decide.
    var decidableCount: Int {
        summary.map(link.decidable) ?? 0
    }
}

extension HubLink {
    /// What waits and this device may decide, by the owner's roster. The badge.
    func decidable(_ summary: HubSummary) -> Int {
        guard let me else { return 0 }
        let counts = summary.pendingByTier
        return (me.mayDecide(.word) ? counts.word : 0) + (me.mayDecide(.strong) ? counts.strong : 0)
    }
}

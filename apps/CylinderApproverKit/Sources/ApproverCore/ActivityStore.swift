import ApprovalProtocol
import Foundation
import HubClient
import Observation

@MainActor
@Observable
final class ActivityStore: ActivityProviding {
    private(set) var filter: ActivityFilter = .notable
    private(set) var box: String?
    private(set) var entries: [ActivityEntry] = []
    private(set) var hasMore = false
    private(set) var days: [DayStats] = []
    private var progress = ListProgress()

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private(set) var items: [ActivityItem] = []
    @ObservationIgnored private var nextBefore: Int64?
    /// Rises with every change of the filter, so a late answer for the old one is dropped.
    @ObservationIgnored private var view = 0
    @ObservationIgnored private lazy var refresher = Refresher { [weak self] in await self?.load() }
    @ObservationIgnored var onLoaded: () -> Void = {}

    private static let pageSize = 50
    private static let dayCount = 14
    /// More than a busy box has in an hour. The rest of a rollup stays a number.
    private static let mostInRollup = 2000

    init(_ link: HubLink) { self.link = link }

    var state: ListState { progress.state(link) }
    var asOf: Date? { progress.asOf }
    /// The cache keeps only the view an app starts with.
    var isDefaultView: Bool { filter == .notable && box == nil }

    func refresh() async { await refresher.run() }
    func refreshSoon() { refresher.runSoon(after: link.pace.gatherReports) }

    func show(_ filter: ActivityFilter, box: String?) async {
        if filter != self.filter || box != self.box {
            self.filter = filter
            self.box = box
            view += 1
            items = []
            entries = []
            nextBefore = nil
            hasMore = false
            progress = ListProgress()
        }
        await refresh()
    }

    private var query: ActivityQuery {
        let level: ActivityLevel =
            switch filter {
            case .notable: .notable
            case .attention: .attention
            case .everything: .routine
            }
        return ActivityQuery(level: level, box: box, limit: Self.pageSize)
    }

    private func load() async {
        let (view, query, box) = (view, query, box)
        do {
            let page = try await link.call { try await $0.activity(query) }
            let stats = try await link.call { try await $0.activityStats(days: Self.dayCount, box: box) }
            guard view == self.view else { return }
            merge(page)
            days = Self.withToday(stats.days, box: box, link)
            progress.loaded(at: link.now)
            onLoaded()
        } catch {
            if view == self.view { progress.failed(error) }
        }
    }

    /// Puts the newest page in front of the older ones that were loaded already. A rollup of the
    /// running hour has moved up with a new number, so its old line goes.
    private func merge(_ page: ActivityPage) {
        let oldest = page.items.map(\.seq).min() ?? 0
        let hours = Set(page.items.compactMap(Self.hour))
        let older =
            page.nextBefore == nil
            ? [] : items.filter { $0.seq < oldest && !(Self.hour($0).map(hours.contains) ?? false) }
        // Without older lines in between there may be a gap: then start over from this page.
        let joins = older.isEmpty || items.contains { $0.seq >= oldest }
        items = page.items + (joins ? older : [])
        if older.isEmpty || !joins { nextBefore = page.nextBefore }
        rebuild()
    }

    private struct Hour: Hashable {
        let box: String
        let from: UnixMs
    }

    private static func hour(_ item: ActivityItem) -> Hour? {
        if case .rollup(let rollup) = item { Hour(box: rollup.box, from: rollup.from) } else { nil }
    }

    func loadMore() async {
        guard let before = nextBefore else { return }
        let view = view
        var query = query
        query.before = before
        let wanted = query
        do {
            let page = try await link.call { try await $0.activity(wanted) }
            // Somebody else loaded meanwhile: this page would be there twice.
            guard view == self.view, before == nextBefore else { return }
            items += page.items.filter { $0.seq < before }
            nextBefore = page.items.isEmpty || page.nextBefore == before ? nil : page.nextBefore
            rebuild()
        } catch {
            if view == self.view { progress.failed(error) }
        }
    }

    func events(in rollup: ActivityRollupModel) async throws(HubProblem) -> [ActivityEventModel] {
        let (from, to) = (UnixMs(rollup.from), UnixMs(rollup.to))
        // The model has the cleaned name of the box. The hub needs its own.
        let box = items.compactMap { if case .rollup(let r) = $0, r.seq == rollup.id { r.box } else { nil } }.first
        do {
            let items = try await link.pages(most: Self.mostInRollup) { api, before in
                let page = try await api.activity(
                    ActivityQuery(
                        level: .routine, box: box ?? rollup.box, from: from, to: to, before: before, limit: 200))
                return (page.items, page.nextBefore)
            }
            return items.compactMap { item in
                guard case .event(let event) = item, event.level == .routine else { return nil }
                return model(event)
            }
        } catch {
            throw error.problem
        }
    }

    func restore(_ items: [ActivityItem], days: [DayStats], asOf: Date?) {
        self.items = items
        self.days = days
        nextBefore = items.map(\.seq).min()
        progress.asOf = asOf
        rebuild()
    }

    func clear() {
        view += 1
        filter = .notable
        box = nil
        items = []
        days = []
        nextBefore = nil
        progress = ListProgress()
        rebuild()
    }

    func rebuild() {
        var seen: Set<Int64> = []
        let entries = items.compactMap { item -> ActivityEntry? in
            guard seen.insert(item.seq).inserted else { return nil }
            return switch item {
            case .event(let event): .event(model(event))
            case .rollup(let rollup): .rollup(model(rollup))
            case .unknown: nil
            }
        }
        if entries != self.entries { self.entries = entries }
        hasMore = nextBefore != nil
    }

    private func model(_ event: ActivityEvent) -> ActivityEventModel {
        let clean = PlainLine.clean
        return ActivityEventModel(
            id: event.seq, level: event.level, at: event.at.date, box: clean(event.box), action: clean(event.action),
            title: clean(event.title), detail: event.detail.map(clean), tier: event.tier, decidedBy: event.decidedBy,
            deviceName: link.deviceName(event.device), claimedJob: event.job.map(AgentText.init),
            profile: event.profile.map(clean), grant: event.grant.map { GrantRef(box: event.box, id: $0) },
            requestID: event.request.flatMap { ApproverLink.isRequestID($0) ? $0 : nil })
    }

    private func model(_ rollup: ActivityRollup) -> ActivityRollupModel {
        let clean = PlainLine.clean
        return ActivityRollupModel(
            id: rollup.seq, from: rollup.from.date, to: rollup.to.date, box: clean(rollup.box), count: rollup.count,
            title: clean(rollup.title),
            groups: rollup.groups.map {
                .init(
                    action: clean($0.action), decidedBy: $0.decidedBy, profile: $0.profile.map(clean),
                    count: $0.count)
            })
    }

    /// A quiet day has no row at the hub. Today gets one with zeros, for the chosen box or for each.
    private static func withToday(_ days: [DayStats], box: String?, _ link: HubLink) -> [DayStats] {
        let parts = Calendar(identifier: .gregorian).dateComponents([.year, .month, .day], from: link.now)
        let today = String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
        let sorted = days.sorted { ($0.day, $1.box) > ($1.day, $0.box) }
        // The hub's date may already be tomorrow here.
        guard !days.contains(where: { $0.day >= today }) else { return sorted }
        let boxes = box.map { [$0] } ?? link.roster?.roster.boxes.map(\.name).sorted() ?? []
        return boxes.map {
            DayStats(day: today, box: $0, auto: 0, word: 0, strong: 0, denied: 0, asked: 0, endedByOwner: 0)
        } + sorted
    }
}

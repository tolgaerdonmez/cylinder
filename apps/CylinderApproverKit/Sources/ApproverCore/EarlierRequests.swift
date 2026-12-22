import ApprovalProtocol
import Foundation
import HubClient
import Observation

/// The last requests that are over. A list of its own next to the waiting ones, so that nothing that
/// goes wrong here touches those.
@MainActor
@Observable
final class EarlierRequests {
    private(set) var requests: [EarlierRequestModel] = []

    @ObservationIgnored private let link: HubLink
    @ObservationIgnored private var rows: [HubRequest] = []
    @ObservationIgnored private var loadedAt: Date?
    /// The requests that were not over when this list was loaded, and those that came since.
    @ObservationIgnored private var open: Set<String> = []
    /// Those not over at the last look.
    @ObservationIgnored private var stillOpen: Set<String> = []
    @ObservationIgnored private var loading: Task<Void, Never>?

    private static let most = 20
    /// A request can come and go between two looks at the waiting ones.
    private static let oldest: TimeInterval = 300

    init(_ link: HubLink) { self.link = link }

    /// The waiting requests were just loaded. Loads this list when it is missing or old, or when one
    /// of them is over now, and only in front. Returns at once.
    func waiting(_ ids: Set<String>) {
        open.formUnion(ids)
        stillOpen = ids
        let isOld = loadedAt.map { link.now.timeIntervalSince($0) > Self.oldest } ?? true
        guard loading == nil, link.isForeground, isOld || somethingIsOver else { return }
        loading = Task { [weak self] in
            while await self?.load() == true, self?.somethingIsOver == true {}
            if !Task.isCancelled { self?.loading = nil }
        }
    }

    private var somethingIsOver: Bool { !open.isSubset(of: stillOpen) }

    /// `false`: failed or stopped. The old list stays, and the next look at the waiting ones tries again.
    private func load() async -> Bool {
        let ids = stillOpen
        let query = RequestQuery(state: .resolved, includeSigned: true, limit: Self.most)
        guard let page = try? await link.call({ try await $0.requests(query) }), !Task.isCancelled else { return false }
        rows = Array(page.requests.prefix(Self.most))
        open.formIntersection(ids)
        loadedAt = link.now
        rebuild()
        return true
    }

    func clear() {
        loading?.cancel()
        loading = nil
        rows = []
        open = []
        stillOpen = []
        loadedAt = nil
        requests = []
    }

    /// Checks every row again, for example under a newer roster.
    func rebuild() {
        var seen: Set<String> = []
        let models = rows.compactMap { row -> EarlierRequestModel? in
            guard ApproverLink.isRequestID(row.id), seen.insert(row.id).inserted, Self.isOver(row.state),
                let checked = Verifier.check(row, link)
            else { return nil }
            let request = if case .verified = checked.trust { checked.request } else { ApprovalRequest?.none }
            return EarlierRequestModel(
                id: row.id, box: request?.box ?? PlainLine.clean(row.box),
                title: request?.title ?? PlainLine.clean(row.title), content: request.map(RequestContent.init),
                resolution: ResolutionModel(row, link))
        }
        if models != requests { requests = models }
    }

    private static func isOver(_ state: RequestState) -> Bool {
        [.approved, .denied, .expired, .withdrawn].contains(state)
    }
}

extension ResolutionModel {
    /// Of a request that is over. Without a resolution nobody decided.
    @MainActor
    fileprivate init(_ row: HubRequest, _ link: HubLink) {
        let resolution = row.resolution
        self.init(
            state: row.state, decision: resolution?.decision, decidedBy: resolution?.decidedBy ?? .system,
            deviceName: resolution?.deviceName.map(PlainLine.clean) ?? link.deviceName(resolution?.device),
            at: resolution?.at.date ?? row.expiresAt.date, note: resolution?.note.map(PlainLine.clean))
    }
}

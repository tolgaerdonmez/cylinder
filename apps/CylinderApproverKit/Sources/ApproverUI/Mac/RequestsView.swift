#if os(macOS)
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// The first screen: what waits for the owner, what his agents hold now, and what was asked before.
public struct RequestsView: View {
    private let session: any SessionProviding
    private let navigation: ApproverNavigation

    public init(session: any SessionProviding, navigation: ApproverNavigation) {
        self.session = session
        self.navigation = navigation
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ConnectionLine(session: session).padding(.horizontal, Metrics.pad).padding(.bottom, 10)
                RequestsList(
                    session: session, isPanel: false, openRequest: { navigation.open(.request(id: $0)) },
                    openRoute: navigation.open, openAccess: { navigation.follow(to: .access) },
                    openActivity: { navigation.follow(to: .activity) })
            }
            .padding(.bottom, 12)
        }
        .refreshable { await session.pending.refresh() }
        .plainContent()
        .navigationTitle(ApproverNavigation.Place.requests.title)
    }
}

extension ApproverNavigation {
    func follow(to place: Place) {
        self.place = place
        self[path: place] = []
    }
}

struct RequestsList: View {
    let session: any SessionProviding
    let isPanel: Bool
    let openRequest: (String) -> Void
    let openRoute: (ApproverRoute) -> Void
    let openAccess: () -> Void
    let openActivity: () -> Void

    private var pending: any PendingProviding { session.pending }
    private var isStale: Bool { pending.state.isStale }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ConnectionBanner(session: session, asOf: pending.state.asOf)
            AttentionBanners(session: session)
            Group {
                waiting
                holding
                if !isPanel { earlier }
                if !session.activity.days.isEmpty {
                    Button(action: openActivity) {
                        TodayLine(days: session.activity.days)
                            .padding(.horizontal, Metrics.pad).padding(.vertical, isPanel ? 12 : 18)
                    }
                    .buttonStyle(.row)
                    .accessibilityHint("Opens the activity")
                }
            }
            .dimmed(isStale)
        }
        .calmChange(of: pending.requests.map(\.id))
    }

    @ViewBuilder private var waiting: some View {
        if !pending.requests.isEmpty {
            SectionHead("Waiting for you", trailing: "\(pending.requests.count)").padding(.vertical, 8)
            ForEach(pending.requests) { request in
                RequestRow(request: request) { openRequest(request.id) }
                Divider().padding(.leading, request.isDangerous && request.failure == nil ? 0 : Metrics.pad + 32)
            }
        } else if pending.state.asOf != nil {
            QuietRow(lastAskedAt: pending.lastAskedAt, isStale: isStale)
                .padding(.horizontal, Metrics.pad).padding(.vertical, 14)
            Divider()
        } else {
            ListStatus(state: pending.state, isEmpty: true)
        }
    }

    // MARK: Holding access now

    private static let mostHoldings = 5

    @ViewBuilder private var holding: some View {
        let grants = session.grants
        if grants.state.asOf != nil {
            let approved = grants.grants.filter { $0.tier != .auto }
            let automatic = grants.counts.auto
            SectionHead("Holding access now").padding(.top, 20).padding(.bottom, isPanel ? 4 : 8)
            if approved.isEmpty, automatic == 0 {
                Text("No agent holds any access.").font(.body).foregroundStyle(.secondary)
                    .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                Divider().padding(.leading, Metrics.pad)
            } else if !pending.requests.isEmpty {
                // Something waits, so this is one line.
                Button(action: openAccess) {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Image(systemName: "key.fill").foregroundStyle(.secondary).frame(minWidth: 22)
                            .accessibilityHidden(true)
                        Text(verbatim: Wording.holdings(approved, automatic: automatic)).font(.body)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Chevron()
                    }
                    .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                }
                .buttonStyle(.row)
                Divider().padding(.leading, Metrics.pad)
            } else {
                // One by one only what the owner approved. The rest is one line, by who gave it.
                let own = approved.filter { $0.giver == .owner }
                let rest = own.dropFirst(Self.mostHoldings) + approved.filter { $0.giver != .owner }
                ForEach(own.prefix(Self.mostHoldings)) { grant in
                    Button { openRoute(.grant(grant.id)) } label: {
                        GrantRow(
                            grant: grant, reach: grant.reach(among: grants.grants),
                            resolution: grant.request(in: pending.earlier)?.resolution)
                            .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                    }
                    .buttonStyle(.row)
                    Divider().padding(.leading, Metrics.pad + 40)
                }
                if !rest.isEmpty || automatic > 0 {
                    Button(action: openAccess) {
                        AutomaticRow(text: restText(Array(rest), automatic, isMore: !own.isEmpty))
                            .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                    }
                    .buttonStyle(.row)
                    Divider().padding(.leading, Metrics.pad)
                }
            }
        }
    }

    private func restText(_ rest: [GrantModel], _ automatic: Int, isMore: Bool) -> String {
        rest.isEmpty
            ? "\(Wording.count(automatic, "grant")), given automatically"
            : (isMore ? "And " : "") + Wording.holdings(rest, automatic: automatic)
    }

    @ViewBuilder private var earlier: some View {
        if !pending.earlier.isEmpty {
            SectionHead("Earlier requests").padding(.top, 20).padding(.bottom, 4)
            ForEach(pending.earlier.prefix(8)) { request in
                EarlierRow(request: request)
                Divider().padding(.leading, Metrics.pad + 32)
            }
        }
    }
}

/// Nothing waits, said as clearly as a request would be.
struct QuietRow: View {
    let lastAskedAt: Date?
    let isStale: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        HStack(alignment: typeSize.isAccessibilitySize ? .top : .center, spacing: 12) {
            Image(systemName: isStale ? "questionmark.circle" : "checkmark.circle.fill").font(.title)
                .foregroundStyle(isStale ? AnyShapeStyle(.secondary) : AnyShapeStyle(Tone.good))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(isStale ? "Nothing was waiting for you" : "Nothing is waiting for you").font(.headline)
                Live(every: 60) { now in
                    Text(verbatim: lastAskedAt.map { "Last asked \(Wording.atMoment($0, now: now))" } ?? "No agent has asked yet")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The hub's counts of today, over all boxes, with a bar.
struct TodayLine: View {
    let days: [DayStats]

    private struct Counts { var auto = 0, asked = 0, denied = 0, total = 0 }
    private var counts: Counts {
        // Newest first: every row of the first day.
        days.filter { $0.day == days.first?.day }.reduce(into: Counts()) {
            $0.auto += $1.auto
            $0.asked += $1.asked
            $0.denied += $1.denied
            $0.total += $1.auto + $1.word + $1.strong + $1.denied
        }
    }

    var body: some View {
        let counts = counts
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: counts.total == 0 ? "No decisions today" : "\(Wording.count(counts.total, "decision")) today")
                .font(.body.weight(.medium))
            if counts.total > 0 {
                Text(verbatim: "\(counts.auto) automatic · \(counts.asked) asked you · \(counts.denied) denied")
                    .font(.footnote).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                GeometryReader { geometry in
                    let part = geometry.size.width / CGFloat(max(1, counts.auto + counts.asked + counts.denied))
                    HStack(spacing: 2) {
                        Capsule().fill(.fill.secondary)
                        if counts.asked > 0 { Capsule().fill(.tint).frame(width: max(5, part * CGFloat(counts.asked))) }
                        if counts.denied > 0 { Capsule().fill(Tone.danger).frame(width: max(5, part * CGFloat(counts.denied))) }
                    }
                }
                .frame(height: 5)
                .accessibilityHidden(true)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
#endif

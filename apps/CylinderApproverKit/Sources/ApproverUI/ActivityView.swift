import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// What happened: attention and notable events one by one, routine ones as a line per box and hour.
public struct ActivityView: View {
    private let session: any SessionProviding
    private let navigation: ApproverNavigation

    public init(session: any SessionProviding, navigation: ApproverNavigation) {
        self.session = session
        self.navigation = navigation
    }

    private var activity: any ActivityProviding { session.activity }

    public var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ConnectionBanner(session: session, asOf: activity.state.asOf)
                if !activity.days.isEmpty {
                    TodayLine(days: activity.days).padding(.horizontal, Metrics.pad).padding(.vertical, 12)
                }
                filters.padding(.horizontal, Metrics.pad).padding(.vertical, 8)
                ListStatus(state: activity.state, isEmpty: activity.entries.isEmpty)
                Live(every: 60) { now in days(now) }.dimmed(activity.state.isStale)
                if activity.hasMore {
                    AsyncButton("Show more") { await activity.loadMore() }
                        .buttonStyle(.bordered).frame(maxWidth: .infinity).padding(.vertical, 14)
                }
                ReportNote()
            }
        }
        .refreshable { await activity.refresh() }
        .plainContent()
        .navigationTitle(ApproverNavigation.Place.activity.title)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu("Box", systemImage: activity.box == nil ? "line.3.horizontal.decrease" : "line.3.horizontal.decrease.circle.fill") {
                    Picker("Box", selection: box) {
                        Text("All boxes").tag(String?.none)
                        ForEach(session.roster.boxes) { Text(verbatim: $0.id).tag(String?.some($0.id)) }
                    }
                    .pickerStyle(.inline)
                }
            }
        }
    }

    private var filters: some View {
        VStack(alignment: .leading, spacing: 8) {
            Picker("Show", selection: filter) {
                Text("Notable").tag(ActivityFilter.notable)
                Text("Asked you").tag(ActivityFilter.attention)
                Text("Everything").tag(ActivityFilter.everything)
            }
            .pickerStyle(.segmented).labelsHidden()
            if let box = activity.box {
                Text(verbatim: "Only \(box)").font(.footnote).foregroundStyle(.secondary)
            }
        }
    }

    private var filter: Binding<ActivityFilter> {
        Binding { activity.filter } set: { new in Task { await activity.show(new, box: activity.box) } }
    }
    private var box: Binding<String?> {
        Binding { activity.box } set: { new in Task { await activity.show(activity.filter, box: new) } }
    }

    // MARK: The list, day by day

    private struct Day: Identifiable {
        let id: Date
        var entries: [ActivityEntry]
    }

    private var byDay: [Day] {
        activity.entries.reduce(into: []) { days, entry in
            let day = Calendar.current.startOfDay(for: entry.at)
            if days.last?.id == day { days[days.count - 1].entries.append(entry) } else { days.append(Day(id: day, entries: [entry])) }
        }
    }

    @ViewBuilder private func days(_ now: Date) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            if activity.entries.isEmpty, activity.state.asOf != nil {
                Text(activity.filter == .attention ? "Nothing asked for you here." : "Nothing happened here yet.")
                    .foregroundStyle(.secondary).padding(.horizontal, Metrics.pad).padding(.vertical, 24)
            }
            ForEach(byDay) { day in
                SectionHead(title(day.id, now)).padding(.top, 14).padding(.bottom, 4)
                ForEach(day.entries) { entry in
                    row(entry)
                    Divider().padding(.leading, Metrics.pad + 32)
                }
            }
        }
    }

    private func title(_ day: Date, _ now: Date) -> String {
        if Calendar.current.isDate(day, inSameDayAs: now) { return "Today" }
        let isYesterday = Calendar.current.date(byAdding: .day, value: -1, to: now)
            .map { Calendar.current.isDate(day, inSameDayAs: $0) } ?? false
        return isYesterday ? "Yesterday" : Wording.day(day)
    }

    @ViewBuilder private func row(_ entry: ActivityEntry) -> some View {
        switch entry {
        case .event(let event):
            if let id = event.requestID {
                Button { navigation.push(.request(id: id), in: .activity) } label: { EventRow(event: event, showsChevron: true) }
                    .buttonStyle(.row)
            } else {
                EventRow(event: event)
            }
        case .rollup(let rollup):
            Button { navigation.push(.rollup(rollup), in: .activity) } label: { RollupRow(rollup: rollup) }
                .buttonStyle(.row)
        }
    }
}

extension ActivityEntry {
    var at: Date {
        switch self {
        case .event(let event): event.at
        case .rollup(let rollup): rollup.from
        }
    }
}

struct EventRow: View {
    let event: ActivityEventModel
    var showsChevron = false

    private var symbol: String {
        if event.action.hasSuffix(".approved") { return "checkmark" }
        if event.action.hasSuffix(".denied") { return "xmark" }
        if event.action.hasSuffix(".failed") || event.action.hasSuffix(".refused") { return "exclamationmark.triangle" }
        if event.action.hasSuffix(".pending") || event.action.hasSuffix(".waiting") { return "questionmark" }
        if event.action.hasSuffix(".ended") || event.action.hasSuffix(".expired") { return "stop" }
        if event.action.hasPrefix("device.") { return "iphone" }
        return "circle.fill"
    }

    private var tone: AnyShapeStyle {
        if event.tier == .strong { return AnyShapeStyle(Tone.danger) }
        return event.level == .attention ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)
    }

    private var second: Text {
        let rest = ([event.box] + [event.detail].compactMap { $0 }).joined(separator: " · ")
        guard let job = event.claimedJob else { return Text(verbatim: rest) }
        return Text("\(Text.agent(job)) on \(Text(verbatim: rest))")
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).font(.footnote.weight(.bold)).foregroundStyle(tone)
                .frame(minWidth: 22).padding(.top, 3).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                FlexRow {
                    Text(verbatim: event.title).font(.body.weight(event.level == .routine ? .regular : .medium))
                    Spacer(minLength: 4)
                    Text(event.at, format: Date.FormatStyle(locale: Wording.locale).hour().minute())
                        .font(.subheadline).foregroundStyle(.secondary).monospacedDigit().keepsItsWidth()
                }
                second.font(.footnote).foregroundStyle(.secondary)
                if let reason = event.orchestratorReason {
                    Text("Your orchestrator decided: \(Text.agent(reason))").font(.footnote).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            if showsChevron { Chevron().padding(.top, 4) }
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 9).padding(.horizontal, Metrics.pad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

struct RollupRow: View {
    let rollup: ActivityRollupModel

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: "bolt.fill").font(.footnote).foregroundStyle(.tertiary).frame(minWidth: 22)
                .accessibilityHidden(true)
            FlexRow {
                Text(verbatim: "\(rollup.count) routine on \(rollup.box)")
                    .font(.subheadline).foregroundStyle(.secondary)
                Spacer(minLength: 4)
                Text(verbatim: Self.hours(rollup)).font(.subheadline).foregroundStyle(.secondary).monospacedDigit()
            }
            Chevron()
        }
        .padding(.vertical, 9).padding(.horizontal, Metrics.pad)
        .accessibilityElement(children: .combine)
    }

    static func hours(_ rollup: ActivityRollupModel) -> String {
        let style = Date.FormatStyle(locale: Wording.locale).hour().minute()
        return "\(rollup.from.formatted(style)) – \(rollup.to.formatted(style))"
    }
}

/// The events behind one line of routine.
struct RollupView: View {
    let session: any SessionProviding
    let rollup: ActivityRollupModel
    @State private var events: [ActivityEventModel]?
    @State private var problem: HubProblem?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: "\(rollup.count) routine events").font(.title3.weight(.semibold))
                    ForEach(Array(rollup.groups.enumerated()), id: \.offset) { _, group in
                        Text(verbatim: "\(group.count) × \(group.action)" + (group.profile.map { " · \($0)" } ?? ""))
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, Metrics.pad).padding(.vertical, 12)
                if let problem {
                    Live { now in
                        Banner(Wording.problem(problem, now: now)) { AsyncButton("Try again") { await load() } }
                    }
                } else if let events {
                    ForEach(events) { event in
                        EventRow(event: event)
                        Divider().padding(.leading, Metrics.pad + 32)
                    }
                    if events.count < rollup.count {
                        Text(verbatim: "The hub still has \(events.count) of these \(rollup.count) one by one.")
                            .font(.footnote).foregroundStyle(.secondary).padding(Metrics.pad)
                    }
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.vertical, 24)
                }
                ReportNote()
            }
        }
        .plainContent()
        .navigationTitle("\(rollup.box), \(RollupRow.hours(rollup))")
        .inlineTitle()
        .task { await load() }
    }

    private func load() async {
        problem = nil
        do throws(HubProblem) { events = try await session.activity.events(in: rollup) } catch { problem = error }
    }
}

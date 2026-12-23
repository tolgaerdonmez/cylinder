// What is looked up: requests that are over, everything that happened, machines and devices.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// Requests that are over, for reading.
struct EarlierPage: View {
    let session: any SessionProviding
    let navigation: PhoneNavigation

    var body: some View {
        let earlier = session.pending.earlier
        PhonePageBody(title: "Earlier") {
            await session.pending.refresh()
        } content: {
            Rows {
                LinkRow(symbol: "list.bullet", name: "Everything that happened", value: "", isLast: true) {
                    navigation.path.append(.activity)
                }
            }
            if earlier.isEmpty {
                Text("No request is over yet.").font(Letters.plain).foregroundStyle(Ink.quiet).padding(Space.l)
            }
            ForEach(earlier) { EarlierCard(request: $0) }
        }
    }
}

struct EarlierCard: View {
    let request: EarlierRequestModel

    private var mark: (symbol: String, tone: Ink) {
        switch request.resolution.state {
        case .approved: ("checkmark", .yes)
        case .denied: ("xmark", .no)
        default: ("clock", .quiet)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Line(symbol: mark.symbol, tone: AnyShapeStyle(mark.tone)) {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: Wording.earlier(request.resolution)).font(Letters.strong)
                    Live(every: 60) { now in
                        Text(verbatim: "\(Wording.moment(request.resolution.at, now: now)), on \(request.box)")
                            .font(Letters.small).foregroundStyle(Ink.quiet)
                    }
                }
                .whole()
            }
            .accessibilityElement(children: .combine)
            // Only from bytes that verify. Else cylinder's title, and nothing an agent wrote.
            if let content = request.content {
                Speech(
                    what: content.explanation.what, why: nil,
                    speaker: "\(content.requester.claimedJob.quoted) said this.", isSmall: true)
            }
            Text(verbatim: request.title).font(Letters.small).foregroundStyle(Ink.quiet).whole()
            if let reason = request.resolution.orchestratorReason {
                Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.", isSmall: true)
            }
        }
        .padding(Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card(lifted: 0)
    }
}

/// Attention and notable events one by one, routine ones as a line per box and hour.
struct ActivityPage: View {
    let session: any SessionProviding
    let openRequest: (String) -> Void

    private var activity: any ActivityProviding { session.activity }

    var body: some View {
        PhonePageBody(title: "What happened", isReport: true) {
            await activity.refresh()
        } content: {
            Picker("Show", selection: Binding { activity.filter } set: { new in Task { await activity.show(new, box: activity.box) } }) {
                Text("Notable").tag(ActivityFilter.notable)
                Text("Asked you").tag(ActivityFilter.attention)
                Text("Everything").tag(ActivityFilter.everything)
            }
            .pickerStyle(.segmented).labelsHidden()
            if !activity.days.isEmpty { Text(verbatim: today).font(Letters.small).foregroundStyle(Ink.quiet).whole().padding(.horizontal, Space.l) }
            if activity.entries.isEmpty {
                Text(activity.state.asOf == nil ? "Asking your Mac…" : "Nothing here yet.")
                    .font(Letters.plain).foregroundStyle(Ink.quiet).padding(Space.l)
            }
            ForEach(ActivityDay.of(activity.entries)) { day in
                Live(every: 60) { now in PageHead(day.title(now)) }
                Rows {
                    ForEach(day.entries) { entry in
                        switch entry {
                        case .event(let event): EventLine(event: event, open: event.requestID.map { id in { openRequest(id) } })
                        case .rollup(let rollup): RollupLine(session: session, rollup: rollup)
                        }
                        if entry.id != day.entries.last?.id { Divider().padding(.leading, Space.mark + Space.m) }
                    }
                }
            }
            if activity.hasMore {
                AsyncButton { await activity.loadMore() } label: { Text("Show more").font(Letters.strong).frame(maxWidth: .infinity, minHeight: 40) }
                    .buttonStyle(.glass)
            }
        }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Picker("Machine", selection: Binding { activity.box } set: { new in Task { await activity.show(activity.filter, box: new) } }) {
                        Text("All machines").tag(String?.none)
                        ForEach(session.roster.boxes) { Text(verbatim: $0.id).tag(String?.some($0.id)) }
                    }
                } label: {
                    Label(
                        activity.box.map { "Only \($0)" } ?? "Machine",
                        systemImage: activity.box == nil ? "line.3.horizontal.decrease" : "line.3.horizontal.decrease.circle.fill")
                }
            }
        }
    }

    private var today: String {
        let days = activity.days.filter { $0.day == activity.days.first?.day }
        func sum(_ value: KeyPath<DayStats, Int>) -> Int { days.reduce(0) { $0 + $1[keyPath: value] } }
        return "Today: \(sum(\.auto)) automatic, \(sum(\.asked)) asked you, \(sum(\.denied)) denied"
    }
}

private struct EventLine: View {
    let event: ActivityEventModel
    /// `nil`: it belongs to no request.
    var open: (() -> Void)?

    private var second: String {
        let who = event.claimedJob == nil ? "" : "\(event.claimedJob.quoted) on "
        return who + ([event.box] + [event.detail].compactMap { $0 }).joined(separator: ", ")
    }

    var body: some View {
        if let open {
            Button(action: open) { line }.buttonStyle(.plain).accessibilityHint("Shows the request")
        } else {
            line
        }
    }

    private var line: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Line(symbol: event.symbol, tone: AnyShapeStyle(event.level == .attention ? AnyShapeStyle(.primary) : AnyShapeStyle(Ink.quiet))) {
                VStack(alignment: .leading, spacing: Space.xs) {
                    FlexRow(spacing: Space.s) {
                        Text(verbatim: event.title).font(event.level == .routine ? Letters.plain : Letters.strong)
                        Spacer(minLength: 0)
                        Text(event.at, format: Date.FormatStyle(locale: Wording.locale).hour().minute())
                            .font(Letters.small).foregroundStyle(Ink.quiet).monospacedDigit()
                    }
                    Text(verbatim: second).font(Letters.small).foregroundStyle(Ink.quiet)
                }
                .multilineTextAlignment(.leading).whole()
            }
            .accessibilityElement(children: .combine)
            if let reason = event.orchestratorReason {
                Speech(what: nil, why: reason, speaker: "Your orchestrator decided, for this reason.", isSmall: true)
                    .padding(.leading, Space.mark + Space.m)
            }
        }
        .padding(.vertical, Space.s + Space.xs)
        .contentShape(Rectangle())
    }
}

/// The routine events of an hour. They open in their place.
private struct RollupLine: View {
    let session: any SessionProviding
    let rollup: ActivityRollupModel
    @State private var isOpen = false
    @State private var events: [ActivityEventModel]?
    @State private var problem: HubProblem?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy) { isOpen.toggle() }
                if isOpen, events == nil { Task { await load() } }
            } label: {
                Line(symbol: isOpen ? "chevron.down" : "chevron.right") {
                    FlexRow(spacing: Space.s) {
                        Text(verbatim: "\(rollup.count) routine on \(rollup.box)").font(Letters.small)
                        Spacer(minLength: 0)
                        Text(verbatim: rollup.hours).font(Letters.small).monospacedDigit()
                    }
                    .foregroundStyle(Ink.quiet)
                }
                .padding(.vertical, Space.s + Space.xs).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? "open" : "closed")
            if isOpen {
                if let events {
                    ForEach(events) { EventLine(event: $0) }
                    if events.count < rollup.count {
                        Text(verbatim: "The hub still has \(events.count) of these \(rollup.count) one by one.")
                            .font(Letters.small).foregroundStyle(Ink.quiet).padding(.vertical, Space.s)
                    }
                } else if let problem {
                    Live { now in
                        CareNote(message: Wording.problem(problem, now: now)) { AsyncButton("Try again") { await load() } }
                    }
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.vertical, Space.m)
                }
            }
        }
    }

    private func load() async {
        problem = nil
        do throws(HubProblem) { events = try await session.activity.events(in: rollup) } catch { problem = error }
    }
}

/// The machines with agents, and the devices that may approve. The owner signed both lists.
struct MachinesPage: View {
    let session: any SessionProviding

    var body: some View {
        let roster = session.roster
        PhonePageBody(title: "Machines") {
            await roster.refresh()
        } content: {
            PageHead("Machines with agents")
            ForEach(roster.boxes) { BoxCard(box: $0) }
            PageHead("Devices that may answer")
            ForEach(roster.devices) { DeviceCard(device: $0) }
            Text("Devices are added and removed on your Mac: in the Mac app under Boxes, or with cy device pair.")
                .font(Letters.small).foregroundStyle(Ink.quiet).whole().padding(.horizontal, Space.l)
        }
        // The counts of the boxes and the last answers are reports that come without an event of their own.
        .task(id: session.menuBar.pending) { await roster.refresh() }
    }
}

/// A name with one line about it, and the rest where it stands.
private struct OpenCard<Content: View>: View {
    let symbol: String
    let name: String
    let line: String
    let isGood: Bool
    @ViewBuilder let content: Content
    @State private var isOpen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(.snappy) { isOpen.toggle() } } label: {
                Line(symbol: symbol) {
                    HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                        VStack(alignment: .leading, spacing: Space.xs) {
                            Text(verbatim: name).font(Letters.title)
                            Text(verbatim: line).font(Letters.small).foregroundStyle(isGood ? Ink.quiet : Ink.care)
                        }
                        .multilineTextAlignment(.leading).whole()
                        Spacer(minLength: 0)
                        Image(systemName: isOpen ? "chevron.down" : "chevron.right").font(Letters.smallStrong)
                            .foregroundStyle(Ink.quiet).accessibilityHidden(true)
                    }
                }
                .padding(.vertical, Space.m).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityValue(isOpen ? "open" : "closed")
            if isOpen { content.padding(.bottom, Space.s) }
        }
        .padding(.horizontal, Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card(lifted: 0)
    }
}

private struct BoxCard: View {
    let box: BoxModel

    private func line(_ now: Date) -> String {
        let seen = box.isFresh ? "Connected" : box.lastSeenAt.map { "Silent, last seen \(Wording.ago($0, now: now))" } ?? "Never seen"
        return "\(seen), \(box.pending) waiting, \(box.activeGrants) with access" + (box.isEnforced ? "" : ". Advisory")
    }

    var body: some View {
        Live { now in
            OpenCard(
                symbol: box.kind == "macos" ? "laptopcomputer" : "server.rack", name: box.id, line: line(now),
                isGood: box.isFresh
            ) {
                if !box.isEnforced {
                    CareNote(
                        message: Message(
                            look: .caution, symbol: "exclamationmark.shield", title: "Advisory only",
                            lines: [
                                "Agents there run as the same user as cylinder. They could act without an approval, so an approval there is a record and not a guard."
                            ]))
                }
                FactPair(name: "Kind", value: Wording.boxKind(box.kind))
                FactPair(name: "Approvals", value: box.isEnforced ? "Enforced" : "Advisory")
                FactPair(name: "Key", value: Fingerprint.grouped(box.keyFingerprint), isExact: true)
            }
        }
    }
}

private struct DeviceCard: View {
    let device: DeviceModel

    var body: some View {
        Live { now in
            let answer = device.lastDecisionAt.map { "Last answer \(Wording.ago($0, now: now))" } ?? "No answer yet"
            OpenCard(
                symbol: device.platform == .ios ? "iphone" : "laptopcomputer", name: device.name,
                line: device.isThisDevice ? "This iPhone. \(answer)" : answer, isGood: true
            ) {
                FactPair(name: "Kind", value: Wording.platform(device.platform))
                FactPair(name: "Approves with", value: Wording.presence(device.presence, on: device.platform))
                FactPair(name: "May decide", value: Wording.tiers(device.tiers))
                FactPair(name: "Added", value: Wording.moment(device.addedAt, now: now))
                FactPair(name: "Last seen", value: device.lastSeenAt.map { Wording.ago($0, now: now) } ?? "Never")
                FactPair(name: "Key", value: Fingerprint.grouped(device.keyFingerprint), isExact: true)
                if device.isThisDevice {
                    Text("To unpair it, go to Settings under the key.").font(Letters.small).foregroundStyle(Ink.quiet)
                } else {
                    VStack(alignment: .leading, spacing: Space.xs) {
                        Text("To remove it, open Boxes in the Mac app, or run on your Mac:").font(Letters.small)
                            .foregroundStyle(Ink.quiet)
                        Text(verbatim: "cy device remove \(Wording.shellWord(device.name))").font(Letters.exact)
                            .unhyphenated().textSelection(.enabled)
                    }
                    .whole().padding(.vertical, Space.s)
                }
            }
        }
    }
}

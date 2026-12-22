import ApprovalProtocol
import ApproverCore
import SwiftUI

/// What the agents hold now: what a person approved one by one, automatic grants by profile.
public struct AccessView: View {
    private let session: any SessionProviding
    private let navigation: ApproverNavigation

    public init(session: any SessionProviding, navigation: ApproverNavigation) {
        self.session = session
        self.navigation = navigation
    }

    public var body: some View {
        let grants = session.grants
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ConnectionBanner(session: session, asOf: grants.state.asOf)
                ListStatus(state: grants.state, isEmpty: grants.grants.isEmpty)
                Group {
                    if grants.grants.isEmpty, grants.state.asOf != nil {
                        Text("No agent holds any access.").foregroundStyle(.secondary)
                            .padding(.horizontal, Metrics.pad).padding(.vertical, 24)
                    }
                    // A tier this app does not know is shown with those that were asked for.
                    let asked = grants.grants.filter { $0.tier != .auto }
                    section("You approved", asked.filter { $0.giver == .owner })
                    section("Your orchestrator approved", asked.filter { $0.giver == .orchestrator })
                    section("Approved otherwise", asked.filter { $0.giver == .other })
                    automatic
                }
                .dimmed(grants.state.isStale)
                ReportNote()
            }
        }
        .refreshable { await grants.refresh() }
        .plainContent()
        .navigationTitle(ApproverNavigation.Place.access.title)
    }

    @ViewBuilder private func section(_ title: String, _ grants: [GrantModel]) -> some View {
        if !grants.isEmpty {
            SectionHead(title, trailing: "\(grants.count)").padding(.top, 16).padding(.bottom, 4)
            ForEach(GrantModel.underTheirParents(GrantModel.strongFirst(grants)), id: \.grant.id) { grant, isUnder in
                Button { navigation.push(.grant(grant.id), in: .access) } label: {
                    GrantRow(
                        grant: grant, reach: grant.reach(among: session.grants.grants),
                        resolution: grant.request(in: session.pending.earlier)?.resolution,
                        showsChevron: true)
                        .padding(.leading, isUnder ? 28 : 0)
                        .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                }
                .buttonStyle(.row)
                Divider().padding(.leading, Metrics.pad + 40)
            }
        }
    }

    @ViewBuilder private var automatic: some View {
        let groups = session.grants.automaticByProfile
        if !groups.isEmpty {
            SectionHead("Automatic", trailing: "\(session.grants.counts.auto)").padding(.top, 16).padding(.bottom, 4)
            ForEach(groups) { group in
                Button { navigation.push(.automatic(profile: group.profile), in: .access) } label: {
                    AutomaticRow(
                        text: group.profile ?? "Without a profile", detail: Wording.count(group.grants.count, "grant"))
                    .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                }
                .buttonStyle(.row)
                Divider().padding(.leading, Metrics.pad + 40)
            }
        }
    }
}

extension ApproverNavigation {
    func push(_ route: ApproverRoute, in place: Place) { self[path: place].append(route) }
}

struct GrantRow: View {
    let grant: GrantModel
    /// For a grant a running job got: what it was approved for.
    var reach: Text?
    /// How its request ended, where that is at hand: when it was approved, and why by an orchestrator.
    var resolution: ResolutionModel?
    var showsChevron = false

    private var who: Text {
        let approved = Wording.decided("approved", by: grant.decidedBy, device: grant.deviceName)
        let rest = " on \(grant.id.box)" + (approved.map { " · \($0)" } ?? "")
        guard let job = grant.claimedJob else { return Text(verbatim: "Agent\(rest)") }
        return Text("\(Text.agent(job))\(Text(verbatim: rest))")
    }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            RowSymbol(
                name: grant.tier == .auto ? "bolt.fill" : "key.fill",
                tone: grant.tier == .auto ? AnyShapeStyle(.secondary) : AnyShapeStyle(.white),
                tile: grant.tier == .strong
                    ? AnyShapeStyle(Tone.dangerFill)
                    : grant.tier == .auto ? AnyShapeStyle(.fill.tertiary) : AnyShapeStyle(.tint)
            )
            .accessibilityLabel(Wording.tier(grant.tier))
            FlexRow(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: grant.headline).font(.body.weight(.medium))
                    if grant.capabilities.count > 1 {
                        Text(verbatim: "and \(Wording.count(grant.capabilities.count - 1, "more thing"))")
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                    if let reach { reach.font(.footnote.weight(.medium)) }
                    Live { now in
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(who)\(Text(verbatim: approvedAt(now)))").font(.footnote).foregroundStyle(.secondary)
                            if let orchestratorReason = resolution?.orchestratorReason {
                                Text("Its reason: \(Text.agent(orchestratorReason))").font(.footnote).foregroundStyle(.secondary)
                            }
                            if let ending = grant.ending {
                                Text(verbatim: Wording.ending(ending, box: grant.id.box, now: now).title)
                                    .font(.footnote.weight(.medium)).foregroundStyle(Tone.caution)
                            }
                        }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                if let end = grant.endsAt {
                    Live { now in
                        let isOver = end <= now
                        let left = Wording.short(end.timeIntervalSince(now))
                        Text(verbatim: isOver ? "ending" : left)
                            .font(.subheadline).foregroundStyle(.secondary).monospacedDigit()
                            .accessibilityLabel(isOver ? "Ending" : "Ends in \(left)")
                    }
                    .keepsItsWidth()
                }
            }
            if showsChevron { Chevron().padding(.top, 4) }
        }
        .multilineTextAlignment(.leading)
        .accessibilityElement(children: .combine)
    }

    private func approvedAt(_ now: Date) -> String {
        guard grant.decidedBy != nil, grant.tier != .auto else { return "" }
        // Never the time of the request: that is not when it was approved.
        if let at = grant.decidedAt ?? resolution?.at { return " \(Wording.atMoment(at, now: now))" }
        return grant.startedAt.map { " · in use since \(Wording.moment($0, now: now))" } ?? ""
    }
}

struct AutomaticRow: View {
    let text: String
    var detail: String?

    var body: some View {
        HStack(spacing: 12) {
            RowSymbol(name: "bolt.fill", tile: AnyShapeStyle(.fill.tertiary)).accessibilityHidden(true)
            FlexRow {
                Text(verbatim: text).font(.body)
                Spacer(minLength: 0)
                if let detail { Text(verbatim: detail).font(.subheadline).foregroundStyle(.secondary) }
            }
            .fixedSize(horizontal: false, vertical: true)
            Chevron()
        }
        .accessibilityElement(children: .combine)
    }
}

/// The automatic grants of one profile.
struct AutomaticView: View {
    let session: any SessionProviding
    let navigation: ApproverNavigation
    let profile: String?

    var body: some View {
        let grants = session.grants.grants.filter { $0.tier == .auto && $0.profile == profile }
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(grants) { grant in
                    Button { navigation.push(.grant(grant.id), in: .access) } label: {
                        GrantRow(grant: grant, showsChevron: true)
                            .padding(.horizontal, Metrics.pad).padding(.vertical, 10)
                    }
                    .buttonStyle(.row)
                    Divider().padding(.leading, Metrics.pad + 40)
                }
                ReportNote()
            }
        }
        .plainContent()
        .navigationTitle(profile ?? "Without a profile")
        .inlineTitle()
    }
}

extension View {
    func inlineTitle() -> some View {
        #if os(iOS)
        navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }
}

/// Why a grant exists, in the agent's words: from the signed request where that is at hand, otherwise as
/// the hub reports it.
struct GrantReason: Equatable {
    let explanation: AgentExplanation
    let isSigned: Bool

    init?(_ grant: GrantModel, _ earlier: [EarlierRequestModel]) {
        let request = grant.request(in: earlier)
        guard let explanation = request?.content?.explanation ?? grant.explanation else { return nil }
        self.explanation = explanation
        isSigned = request != nil
    }

    var signature: String {
        isSigned ? "Written by the agent, in the request it made." : "Written by the agent. Nobody has checked it."
    }
}

/// One grant: what it allows, who has it, when it ends, and the way to end it now.
struct GrantView: View {
    let session: any SessionProviding
    let reference: GrantRef
    @State private var asksToEnd = false

    private var grant: GrantModel? { session.grants.grants.first { $0.id == reference } }

    var body: some View {
        ScrollView {
            if let grant {
                content(grant)
            } else {
                Text("This access is not in the hub's list. It has ended, or the box has not reported it yet.")
                    .foregroundStyle(.secondary).padding(Metrics.pad).padding(.top, 20)
            }
        }
        .refreshable { await session.grants.refresh() }
        .plainContent()
        .navigationTitle("Access")
        .inlineTitle()
    }

    private func content(_ grant: GrantModel) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if let ending = grant.ending {
                Live { now in Banner(Wording.ending(ending, box: grant.id.box, now: now)) }
            }
            VStack(alignment: .leading, spacing: Metrics.gap) {
                FlexRow(alignment: .center, spacing: 12) {
                    Text(verbatim: grant.title).font(.title2.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    Chip(tier: grant.tier, filled: true)
                }
                Text("This agent can:").font(.subheadline).foregroundStyle(.secondary)
                ForEach(Array(grant.sortedCapabilities.enumerated()), id: \.offset) { CapabilityRow(capability: $1) }
                if let reason = GrantReason(grant, session.pending.earlier) {
                    Divider()
                    AgentLetter(explanation: reason.explanation, signature: reason.signature)
                }
                if let reason = grant.request(in: session.pending.earlier)?.resolution.orchestratorReason {
                    OrchestratorReason(reason: reason)
                }
                if let command = grant.command { AgentCommandView(command: command) }
                Divider()
            }
            .padding(Metrics.pad)
            Live { now in facts(grant, now) }
            if canEnd(grant) {
                Button(role: .destructive) { asksToEnd = true } label: {
                    Text("End this access").frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered).controlSize(.large).tint(.red)
                .disabled(!session.connection.allowsActions)
                .padding(.horizontal, Metrics.pad).padding(.top, 16)
                .confirmationDialog("End “\(grant.title)” now?", isPresented: $asksToEnd, titleVisibility: .visible) {
                    Button("End it", role: .destructive) { Task { await session.grants.end(reference) } }
                } message: {
                    Text(verbatim: endText(grant))
                }
            }
            ReportNote()
        }
    }

    private func canEnd(_ grant: GrantModel) -> Bool {
        switch grant.ending {
        case nil, .refused?, .expired?, .failed?: true
        default: false
        }
    }

    private func endText(_ grant: GrantModel) -> String {
        let others = session.grants.endingWith(reference).count
        let more = others == 0 ? "" : " \(Wording.count(others, "grant")) made from it \(others == 1 ? "ends" : "end") too."
        return "The agent on \(grant.id.box) loses this access.\(more)"
    }

    @ViewBuilder private func facts(_ grant: GrantModel, _ now: Date) -> some View {
        FlexRow(spacing: 12) {
            Text("Agent").foregroundStyle(.secondary)
            Spacer(minLength: 0)
            AgentName(name: grant.claimedJob)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Metrics.pad).padding(.vertical, 8)
        .accessibilityElement(children: .combine)
        FactRow("Box", grant.id.box)
        if let decided = Wording.decided("Approved", by: grant.decidedBy, device: grant.deviceName) {
            FactRow("Given", grant.tier == .auto ? "Automatically, by your policy" : decided)
        }
        FactRow("Asked", Wording.moment(grant.createdAt, now: now))
        if let at = grant.decidedAt ?? grant.request(in: session.pending.earlier)?.resolution.at {
            FactRow("Approved", Wording.moment(at, now: now))
        }
        ForEach(Array(grant.refused.enumerated()), id: \.offset) { FactRow("Refused", $1.text) }
        if let started = grant.startedAt { FactRow("In use since", Wording.moment(started, now: now)) }
        FactRow("Last used", grant.lastUsedAt.map { Wording.ago($0, now: now) } ?? "Not yet")
        if let idle = grant.idleExpiresAt { FactRow("Ends if not used", Wording.moment(idle, now: now)) }
        if let end = grant.maxExpiresAt { FactRow("Ends at the latest", Wording.moment(end, now: now)) }
        if let reach = grant.reach(among: session.grants.grants) {
            FlexRow(spacing: 12) {
                Text("Approved for").foregroundStyle(.secondary)
                Spacer(minLength: 0)
                reach
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Metrics.pad).padding(.vertical, 8)
            .accessibilityElement(children: .combine)
        }
        if let parent = grant.parent { FactRow("Made from", parent.id, monospaced: true) }
        if !grant.children.isEmpty { FactRow("Grants made from it", "\(session.grants.endingWith(reference).count)") }
        FactRow("Mode", grant.mode)
        FactRow("Grant", grant.id.id, monospaced: true)
    }
}

extension GrantModel {
    /// The approved request behind it. With `content` only when its bytes verify, so also only then
    /// found here. Grant ids are unique per box only.
    func request(in earlier: [EarlierRequestModel]) -> EarlierRequestModel? {
        earlier.first {
            $0.resolution.state == .approved && $0.box == id.box && $0.content?.grant?.grant == id.id
        }
    }

    static func strongFirst(_ grants: [GrantModel]) -> [GrantModel] {
        grants.filter { $0.tier == .strong } + grants.filter { $0.tier != .strong }
    }

    /// Each grant right after the one it was made from, where that is in the list too.
    static func underTheirParents(_ grants: [GrantModel]) -> [(grant: GrantModel, isUnder: Bool)] {
        let ids = Set(grants.map(\.id))
        // A parent that names itself, or two that name each other, must not make a grant vanish.
        var shown: Set<GrantRef> = []
        var rows: [(grant: GrantModel, isUnder: Bool)] = []
        func add(_ grant: GrantModel, isUnder: Bool) {
            guard shown.insert(grant.id).inserted else { return }
            rows.append((grant, isUnder))
            for child in grants where child.parent == grant.id { add(child, isUnder: true) }
        }
        for grant in grants where grant.parent.map({ !ids.contains($0) }) ?? true { add(grant, isUnder: false) }
        for grant in grants { add(grant, isUnder: false) }
        return rows
    }

    /// `One run`, or whose job it extends. `nil` for any other grant.
    func reach(among grants: [GrantModel]) -> Text? {
        switch scope {
        case .once?: return Text("One run")
        case .job?:
            let parent = grants.first { $0.id == self.parent }
            if let job = parent?.claimedJob, !job.description.isEmpty { return Text("Extends \(Text.agent(job))") }
            return Text(verbatim: self.parent.map { "Extends \($0.id)" } ?? "Until the job ends")
        case let other?: return Text(verbatim: other.rawValue)
        case nil: return nil
        }
    }
}

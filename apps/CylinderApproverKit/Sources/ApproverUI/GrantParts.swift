// Who has access, with ending it, and one grant in full. Both apps show these; the iPhone on cards.
import ApprovalProtocol
import ApproverCore
import SwiftUI

extension GrantModel {
    /// Ending it can be asked for now.
    var canEnd: Bool {
        guard state == .active else { return false }
        return switch ending {
        case nil, .refused?, .expired?, .failed?: true
        default: false
        }
    }
}

struct PageHead: View {
    let title: String
    init(_ title: String) { self.title = title }
    var body: some View {
        Text(verbatim: title).font(Letters.smallStrong).foregroundStyle(Ink.quiet)
            .padding(.horizontal, Space.l).padding(.top, Space.s)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Rows in one card.
struct Rows<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }
            .padding(.horizontal, Space.l).padding(.vertical, Space.s)
            .card(lifted: 0)
    }
}

struct LinkRow: View {
    let symbol: String
    let name: String
    let value: String
    var isLast = false
    @Environment(\.isFlat) private var isFlat
    let act: () -> Void

    private var words: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s) {
            FlexRow(spacing: Space.s) {
                Text(verbatim: name).font(Letters.plain).whole()
                Spacer(minLength: 0)
                Text(verbatim: value).font(Letters.small).foregroundStyle(Ink.quiet).whole()
            }
            Image(systemName: "chevron.right").font(Letters.smallStrong).foregroundStyle(Ink.quiet)
                .accessibilityHidden(true)
        }
    }

    var body: some View {
        Button(action: act) {
            Group { if isFlat { words } else { Line(symbol: symbol) { words } } }
            .padding(.vertical, Space.m).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        if !isLast, !isFlat { Divider().padding(.leading, Space.mark + Space.m) }
    }
}

/// `On devbox, approved on phone at 9:12`, and what it was approved for.
struct GrantLine: View {
    let session: any SessionProviding
    let grant: GrantModel
    let now: Date

    private var text: String {
        var text = "On \(grant.id.box)"
        if let who = Wording.decided("approved", by: grant.decidedBy, device: grant.deviceName) {
            // Never the time it was asked for: that is not when it was approved.
            let at = grant.decidedAt ?? grant.request(in: session.pending.earlier)?.resolution.at
            text += ", \(who)" + (at.map { " \(Wording.atMoment($0, now: now))" } ?? "")
        }
        return text
    }

    private var reach: String? {
        switch grant.scope {
        case .once?: return "For one run."
        case .job?:
            let parent = session.grants.grants.first { $0.id == grant.parent }
            return "Goes with \(parent?.claimedJob.quoted ?? "the job"), until that ends."
        default: return nil
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(verbatim: text)
            if let reach { Text(verbatim: reach) }
        }
        .font(Letters.small).foregroundStyle(Ink.quiet).whole()
    }
}

/// Allowed and refused, in cylinder's words.
struct GrantThings: View {
    let grant: GrantModel

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            ForEach(Array(grant.sortedCapabilities.enumerated()), id: \.offset) { _, thing in
                Line(symbol: "checkmark", tone: AnyShapeStyle(Ink.yes)) { Text(verbatim: thing.text).font(Letters.plain).whole() }
                    .accessibilityElement(children: .combine)
            }
            ForEach(Array(grant.refused.enumerated()), id: \.offset) { _, thing in
                Line(symbol: "xmark", tone: AnyShapeStyle(Ink.no)) {
                    Text(verbatim: thing.text).font(Letters.plain).strikethrough().foregroundStyle(Ink.quiet).whole()
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Refused: \(thing.text)")
            }
        }
    }
}

/// How long it still lasts, or where ending it stands, and the way to end it.
struct EndLine: View {
    let session: any SessionProviding
    let grant: GrantModel

    private func lasts(_ now: Date) -> String {
        let used = grant.lastUsedAt.map { "used \(Wording.ago($0, now: now))" } ?? "not used yet"
        guard let end = grant.endsAt else { return used }
        return "\(Wording.timeLeft(until: end, now: now)), \(used)"
    }

    var body: some View {
        FlexRow(alignment: .center, spacing: Space.s) {
            Live { now in
                VStack(alignment: .leading, spacing: Space.xs) {
                    if let ending = grant.ending {
                        let message = Wording.ending(ending, box: grant.id.box, now: now)
                        Text(verbatim: message.title).font(Letters.smallStrong).foregroundStyle(Ink.care)
                        ForEach(message.lines, id: \.self) { Text(verbatim: $0) }
                    } else {
                        Text(verbatim: lasts(now))
                    }
                }
                .font(Letters.small).foregroundStyle(Ink.quiet).whole()
            }
            Spacer(minLength: 0)
            if grant.canEnd { EndButton(session: session, grant: grant) }
        }
    }
}

/// Two taps on the same place, so that no dialog comes up and no job loses its access by accident. The
/// second one counts only after a moment: a double tap is one.
struct EndButton: View {
    let session: any SessionProviding
    let grant: GrantModel
    @State private var askedAt: Date?
    /// Red stands out in a list of cards; on one plain ground it would be on every line.
    @Environment(\.isFlat) private var isFlat

    var body: some View {
        let others = session.grants.endingWith(grant.id).count
        let asks = askedAt != nil
        Button {
            if let askedAt {
                guard askedAt.timeIntervalSinceNow < -0.4 else { return }
                self.askedAt = nil
                Feel.now(.arm)
                Task { await session.grants.end(grant.id) }
            } else {
                let now = Date.now
                withAnimation(.snappy) { askedAt = now }
                Task {
                    try? await Task.sleep(for: .seconds(4))
                    if askedAt == now { withAnimation(.snappy) { askedAt = nil } }
                }
            }
        } label: {
            // What was made from it ends too, and he is told before.
            Text(verbatim: !asks ? "End" : others == 0 ? "End now?" : "End this and \(others) made from it?")
                .font(Letters.smallStrong)
                .foregroundStyle(asks ? AnyShapeStyle(.white) : isFlat ? AnyShapeStyle(.primary) : AnyShapeStyle(Ink.no))
                .padding(.horizontal, Space.m).padding(.vertical, Space.s)
                .background(asks ? Ink.noFill : Ink.speech, in: Capsule())
                // A finger needs 44 points, the eye does not.
                .padding(.vertical, 5).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
        .padding(.vertical, -5)
        .disabled(!session.connection.allowsActions)
        .accessibilityLabel(asks ? "End it now, once more" : "End \(grant.claimedJob.quoted)")
    }
}

/// One grant: why it exists, what it allows, and the way to end it now.
struct GrantDetails: View {
    let session: any SessionProviding
    let reference: GrantRef

    var body: some View {
        if let grant = session.grants.grants.first(where: { $0.id == reference }) { content(grant) } else {
            Text("This access is not in the hub's list. It has ended, or the box has not reported it yet.")
                .font(Letters.plain).foregroundStyle(Ink.quiet).whole().padding(Space.l)
        }
    }

    @ViewBuilder private func content(_ grant: GrantModel) -> some View {
        VStack(alignment: .leading, spacing: Space.l) {
            VStack(alignment: .leading, spacing: Space.xs) {
                Text(verbatim: grant.title).font(Letters.title).whole().accessibilityAddTraits(.isHeader)
                Text(verbatim: Wording.tier(grant.tier)).font(Letters.small)
                    .foregroundStyle(grant.tier == .strong ? Ink.care : Ink.quiet)
            }
            if let reason = GrantReason(grant, session.pending.earlier) {
                Speech(
                    what: reason.explanation.what, why: reason.explanation.why, command: grant.command,
                    speaker: "\(grant.claimedJob.quoted) says this. "
                        + (reason.isSigned ? "From the request you answered." : "Nobody has checked it."))
            } else if let command = grant.command {
                Speech(what: nil, why: nil, command: command, speaker: "\(grant.claimedJob.quoted) says this. Not checked.")
            }
            if let reason = grant.request(in: session.pending.earlier)?.resolution.orchestratorReason {
                Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.")
            }
            GrantThings(grant: grant)
            EndLine(session: session, grant: grant)
        }
        .padding(Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card(lifted: 0)
        Rows {
            Live { now in
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(facts(grant, now).enumerated()), id: \.offset) { index, fact in
                        if index > 0 { Divider() }
                        FactPair(name: fact.0, value: fact.1)
                    }
                }
            }
        }
        Rows {
            VStack(alignment: .leading, spacing: Space.s) {
                Text("Exact permissions").font(Letters.small).foregroundStyle(Ink.quiet)
                ForEach(Array(grant.sortedCapabilities.enumerated()), id: \.offset) { _, capability in
                    Text(verbatim: capability.capability).font(Letters.exact).unhyphenated().textSelection(.enabled).whole()
                }
            }
            .padding(.vertical, Space.m)
        }
    }

    private func facts(_ grant: GrantModel, _ now: Date) -> [(String, String)] {
        var facts = [("Agent", grant.claimedJob.quoted), ("Machine", grant.id.box)]
        if grant.tier == .auto {
            facts.append(("Given", "Automatically, by your rules"))
        } else if let decided = Wording.decided("Approved", by: grant.decidedBy, device: grant.deviceName) {
            facts.append(("Given", decided))
        }
        facts.append(("Asked", Wording.moment(grant.createdAt, now: now)))
        if let at = grant.decidedAt ?? grant.request(in: session.pending.earlier)?.resolution.at {
            facts.append(("Approved", Wording.moment(at, now: now)))
        }
        if let started = grant.startedAt { facts.append(("In use since", Wording.moment(started, now: now))) }
        facts.append(("Last used", grant.lastUsedAt.map { Wording.ago($0, now: now) } ?? "Not yet"))
        if let idle = grant.idleExpiresAt { facts.append(("Ends if not used", Wording.moment(idle, now: now))) }
        if let end = grant.maxExpiresAt { facts.append(("Ends at the latest", Wording.moment(end, now: now))) }
        if let scope = grant.scope { facts.append(("Approved for", Wording.scope(scope))) }
        if let parent = grant.parent { facts.append(("Made from", parent.id)) }
        let others = session.grants.endingWith(reference).count
        if others > 0 { facts.append(("Ends with it", Wording.count(others, "grant"))) }
        facts += [("Mode", grant.mode), ("Grant", grant.id.id)]
        return facts
    }
}

/// A name and its value.
struct FactPair: View {
    let name: String
    let value: String
    var isExact = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        FlexRow(spacing: Space.m) {
            Text(verbatim: name).font(Letters.small).foregroundStyle(Ink.quiet)
            Spacer(minLength: 0)
            Text(verbatim: value).font(isExact ? Letters.exact : Letters.plain).unhyphenated()
                .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                .textSelection(.enabled)
        }
        .whole()
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, Space.s + Space.xs)
        .accessibilityElement(children: .combine)
    }
}

/// What the owner's rules gave, by profile.
struct AutomaticList: View {
    let session: any SessionProviding
    let open: (GrantRef) -> Void

    var body: some View {
        let groups = session.grants.automaticByProfile
        if groups.isEmpty {
            Text("Your rules gave nothing that is still in use.").font(Letters.plain).foregroundStyle(Ink.quiet)
                .padding(Space.l)
        }
        ForEach(groups) { group in
            PageHead(group.profile ?? "Without a profile")
            Rows {
                ForEach(group.grants) { grant in
                    LinkRow(
                        symbol: "key", name: grant.claimedJob.quoted, value: grant.id.box,
                        isLast: grant.id == group.grants.last?.id
                    ) { open(grant.id) }
                }
            }
        }
    }
}

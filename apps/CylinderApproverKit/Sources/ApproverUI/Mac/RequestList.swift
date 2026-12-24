#if os(macOS)
// How many wait, one line for each, and a few words for the rest of the app.
import ApproverCore
import SwiftUI

struct RequestList: View {
    let inbox: Inbox
    let openSettings: () -> Void
    let quit: () -> Void

    private var session: any SessionProviding { inbox.session }

    private var title: String {
        let count = inbox.waiting.count, isKnown = session.pending.state.asOf != nil
        if count > 0 { return "\(count) \(isCutOff ? count == 1 ? "was waiting" : "were waiting" : "waiting")" }
        return switch session.connection {
        case .live: isKnown ? "Nothing is waiting" : "Looking…"
        case .connecting: "Looking…"
        // Nobody knows what waits now.
        case .unavailable: isKnown ? "Nothing was waiting" : "Not known"
        }
    }
    private var isCutOff: Bool { if case .unavailable = session.connection { true } else { false } }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Space.s) {
                Text(verbatim: title).font(Letters.title).contentTransition(.identity).accessibilityAddTraits(.isHeader)
                    .fixedSize()
                Spacer(minLength: 0)
                LastAnswer(inbox: inbox).layoutPriority(1)
            }
            .padding(.leading, Size.page).padding(.trailing, Space.l).frame(height: Size.head)
            if SessionNotes.hasOne(session) {
                SessionNotes(session: session).padding(.horizontal, Size.page).padding(.bottom, Space.l)
            }
            if !inbox.lines.isEmpty {
                Capped(most: Size.request(in: inbox.room) - 2 * Size.head) {
                    ScrollView {
                        VStack(spacing: 0) { ForEach(inbox.lines) { RequestLine(inbox: inbox, card: $0).transition(.opacity) } }
                    }
                    .modifier(Fades())
                }
                .background { PointerProbe(inbox: inbox, part: .lines) }
                .onHover { _ in inbox.update() }
            } else if let asked = session.pending.lastAskedAt {
                Live(every: 60) { now in
                    Text(verbatim: "Last asked \(Wording.atMoment(asked, now: now)).").font(Letters.small).foregroundStyle(Ink.quiet)
                }
                .padding(.horizontal, Size.page).padding(.bottom, Space.s)
            }
            foot
        }
    }

    private var foot: some View {
        let count = session.grants.counts.word + session.grants.counts.strong
        return HStack(spacing: 0) {
            word(session.grants.state.asOf == nil || count == 0 ? "Access" : "\(count) with access", .access)
            Spacer(minLength: 0)
            word("Earlier", .earlier)
            Spacer(minLength: 0)
            word("Machines", .machines)
            Spacer(minLength: 0)
            MoreMenu(openSettings: openSettings, quit: quit)
        }
        .padding(.horizontal, Size.page - Space.m).frame(height: Size.head)
        .background { PointerProbe(inbox: inbox, part: .foot) }
        .onHover { _ in inbox.update() }
    }

    private func word(_ text: String, _ place: Inbox.Place) -> some View {
        Button { inbox.go(to: place) } label: { Text(verbatim: text).font(Letters.small).foregroundStyle(Ink.quiet) }
            .buttonStyle(Quiet())
    }
}

struct MoreMenu: View {
    let openSettings: () -> Void
    let quit: () -> Void

    var body: some View {
        Menu {
            Button("Settings…", action: openSettings)
            Divider()
            Button("Quit Cylinder Approver", action: quit)
        } label: {
            Image(systemName: "ellipsis").font(Letters.smallStrong).foregroundStyle(Ink.quiet)
        }
        .menuStyle(.button).menuIndicator(.hidden).buttonStyle(Quiet())
        .accessibilityLabel("More")
    }
}

/// What a yes would give, in cylinder's words, never cut, and how long it still waits. The sign only where he
/// should look closely. Under the pointer the time makes room for "Deny"; a yes is only on the open request.
private struct RequestLine: View {
    let inbox: Inbox
    let card: Card

    var body: some View {
        Live(every: 5) { now in
            let line = Words.line(card.drawn)
            let more = line.more > 0 ? "and\u{A0}\(line.more)\u{A0}more" : ""
            let end = card.content?.expiresAt
            let isLeft = inbox.isLeft(card), isOver = isLeft || inbox.isOver(card)
            let hasSign = Words.asksForLook(card.drawn), hasNo = inbox.canDeny(card), showsNo = hasNo && inbox.pointed == card.id
            Button { inbox.pick(card) } label: {
                HStack(spacing: Space.m) {
                    Text("\(Text(verbatim: line.what).foregroundStyle(isOver ? AnyShapeStyle(Ink.quiet) : AnyShapeStyle(.primary))) \(Text(verbatim: more).foregroundStyle(Ink.quiet))")
                        .font(Letters.plain).unhyphenated().multilineTextAlignment(.leading).whole()
                    Spacer(minLength: 0)
                    // As wide as "Deny" at least, so that it covers no word and no line breaks anew.
                    Text(verbatim: note(isLeft, isOver, end, now) ?? "").font(Letters.small).monospacedDigit().foregroundStyle(Ink.quiet)
                        .fixedSize().frame(minWidth: Size.deny, alignment: .trailing).opacity(showsNo ? 0 : 1)
                    // Its place is always there: so the times, and "Deny", are below each other.
                    Sign().opacity(hasSign && !isOver ? 1 : 0)
                }
            }
            .buttonStyle(LineField(hasKeys: inbox.usesKeys && inbox.cursor == card.id))
            .help(isLeft ? "Denied" : isOver ? "It is over" : tip(end, now))
            .accessibilityLabel("\(hasSign ? "Look closely. " : "")\(line.what)\(more.isEmpty ? "" : " " + more). \(isLeft ? "Denied" : isOver ? "It is over" : tip(end, now))")
            .accessibilityActions { if hasNo { Button("Deny") { inbox.deny(card) } } }
            .overlay(alignment: .trailing) {
                if showsNo {
                    Button("Deny") { inbox.deny(card) }.font(Letters.smallStrong).buttonStyle(Quiet(hasField: true))
                        .padding(.trailing, Size.page + Size.sign + Space.m)
                }
            }
            .onHover { isIn in
                if isIn { inbox.pointed = card.id } else if inbox.pointed == card.id { inbox.pointed = nil }
            }
        }
    }

    private func note(_ isLeft: Bool, _ isOver: Bool, _ end: Date?, _ now: Date) -> String? {
        if isLeft { return "Denied" }
        if isOver { return "Over" }
        if case .notDelivered = card.stand { return "Not delivered" }
        if card.request?.canDeny == false { return "Not on this Mac" }
        guard let end, end.timeIntervalSince(now) < Choices.saysTimeBelow else { return nil }
        return Wording.timeLeft(until: end, now: now)
    }

    /// Who asks and how long it waits, for who rests the pointer on the line.
    private func tip(_ end: Date?, _ now: Date) -> String {
        guard let request = card.request else { return "" }
        let who = card.content.map { "From \($0.requester.claimedJob.quoted) on " } ?? "From "
        return who + request.box + (end.map { ", \(Wording.timeLeft(until: $0, now: now))" } ?? "")
    }
}

/// The one sign: look closely.
struct Sign: View {
    var body: some View {
        Image(systemName: "exclamationmark.triangle.fill").font(Letters.small).foregroundStyle(Ink.care).frame(width: Size.sign)
            .accessibilityLabel("Look closely")
    }
}

/// The last answer and what can still be done about it, for a few seconds, far away from the two answers.
struct LastAnswer: View {
    let inbox: Inbox

    var body: some View {
        if let outcome = inbox.outcome, inbox.writing == nil {
            Live(every: 1) { now in
                HStack(spacing: Space.s) {
                    // Two lines for a long name of a box, or larger text: the head is high enough for them.
                    Text(verbatim: inbox.text(outcome, now: now)).font(Letters.small).foregroundStyle(Ink.quiet)
                        .lineLimit(2).minimumScaleFactor(0.8).multilineTextAlignment(.trailing)
                    Group {
                        if inbox.canShow(outcome) {
                            Button("Show") { inbox.open(outcome.card.id) }
                        } else if outcome.stage == .undo {
                            if inbox.offersNote(outcome), inbox.current?.motion != .asking { Button("Say why") { inbox.write(outcome) } }
                            Button { inbox.undo(outcome) } label: {
                                HStack(spacing: Space.s) {
                                    Drain(from: outcome.from, until: outcome.until, isHeld: outcome.isHeld)
                                    Text("Undo")
                                }
                            }
                            .accessibilityLabel("Undo")
                        } else if inbox.canEnd(outcome) {
                            Button("End it") { inbox.end(outcome) }
                        }
                    }
                    .font(Letters.smallStrong).buttonStyle(Quiet(hasField: true))
                }
            }
            .transition(.opacity)
        }
    }
}
#endif

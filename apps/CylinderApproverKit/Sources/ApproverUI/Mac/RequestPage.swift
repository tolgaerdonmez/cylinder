#if os(macOS)
// One request on the whole panel. From one to the next only its words change: the way back above them and the
// two answers below them stand still, and do not even fade.
import ApprovalProtocol
import ApproverCore
import SwiftUI

struct RequestPage: View {
    let inbox: Inbox
    let card: Card

    var body: some View {
        VStack(spacing: 0) {
            PageTop(inbox: inbox)
            let sight = inbox.sight(of: card)
            ZStack {
                RequestText(inbox: inbox, card: card, sight: sight).id(sight)
                    .transition(PanelPages.dissolve(isStill: inbox.reduceMotion))
            }
            AnswerBar(inbox: inbox, card: card)
        }
    }
}

/// The way back, and what can still be done about the last answer. That comes and goes without moving anything.
struct PageTop: View {
    let inbox: Inbox

    var body: some View {
        let count = inbox.waiting.count
        HStack(spacing: Space.s) {
            Button { inbox.back() } label: {
                HStack(spacing: Space.s) {
                    Image(systemName: "chevron.left")
                    Text(verbatim: count == 0 || inbox.pages.count > 1 ? "Back" : "\(count) waiting").contentTransition(.identity)
                }
                .font(Letters.smallStrong).foregroundStyle(Ink.quiet)
            }
            .buttonStyle(Quiet())
            .accessibilityLabel(inbox.pages.count > 1 ? "Back" : "Back to the list, \(count) waiting")
            .padding(.leading, -Space.m)
            Spacer(minLength: 0)
            LastAnswer(inbox: inbox).layoutPriority(1)
        }
        .padding(.leading, Size.page).padding(.trailing, Space.l).frame(height: Size.head)
    }
}

private struct RequestText: View {
    let inbox: Inbox
    let card: Card
    let sight: Inbox.Sight
    @State private var position = ScrollPosition()

    var body: some View {
        ScrollViewReader { scroll in
            page.environment(\.showDetails) { part in
                // After it is laid out.
                Task { withAnimation(inbox.change) { scroll.scrollTo(part, anchor: part == .exact ? .top : .bottom) } }
            }
        }
    }

    private var page: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Size.page) { content }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Size.page).padding(.bottom, Space.s)
        }
        .modifier(Fades())
        .scrollPosition($position)
        .onScrollGeometryChange(for: Bool.self) { $0.containerSize.height > 0 && $0.below < 8 } action: {
            inbox.reached(end: $1, of: sight)
        }
        .onChange(of: inbox.readsOn) { withAnimation(inbox.change) { position.scrollTo(edge: .bottom) } }
        // What is still missing is above.
        .onChange(of: card.bumps) {
            if card.strainedBy != .tooSoon { withAnimation(inbox.change) { position.scrollTo(edge: .top) } }
        }
        .onChange(of: card.stand) { position.scrollTo(edge: .top) }
        // Locked while he is asked, and never faded: this is what he confirms.
        .allowsHitTesting(card.motion == .resting)
    }

    @ViewBuilder private var content: some View {
        switch card.stand {
        case .loading:
            if let drawn = card.drawn { open(drawn) } else { Text("Asking your hub…").font(Letters.plain).foregroundStyle(Ink.quiet) }
        case .over, .waitingForBox:
            ended
            if let drawn = card.drawn, let content = drawn.content { ReadOnly(drawn: drawn, content: content) }
        case .notDelivered:
            Live { now in if let message = message(now) { CareNote(message: message) } }
            if let drawn = card.drawn, let content = drawn.content { ReadOnly(drawn: drawn, content: content) }
        case .open:
            notes
            if let drawn = card.drawn { open(drawn) }
        }
    }

    private func message(_ now: Date) -> Message? { Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: now) }

    private var ended: some View {
        Live { now in
            if let message = message(now) {
                VStack(alignment: .leading, spacing: Space.s) {
                    Text(verbatim: message.title).font(Letters.title).accessibilityAddTraits(.isHeader)
                    ForEach(message.lines, id: \.self) { Text(verbatim: $0).font(Letters.plain).lineSpacing(3).foregroundStyle(Ink.quiet) }
                    if case .decidedElsewhere(let resolution, _) = card.phase, let reason = resolution.orchestratorReason {
                        Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.").padding(.top, Space.xs)
                    }
                }
                .whole()
            }
        }
    }

    /// What happened to it before, over everything else.
    @ViewBuilder private var notes: some View {
        if let decision = card.decision, let notice = decision.notice {
            switch notice {
            case .changed, .refused: CareNote(message: Wording.notice(notice)) { Button("OK") { decision.dismissNotice() } }
            default: EmptyView()
            }
        }
        if inbox.session.mustPairAgainToApprove { SessionNotes(session: inbox.session) }
        if let request = card.request, let refusal = request.lastRefusal, card.content != nil {
            CareNote(message: Wording.refusedBefore(refusal, box: request.box))
        }
        if case .elsewhere(let devices)? = card.request?.decidability { CareNote(message: Wording.elsewhere(devices)) }
    }

    @ViewBuilder private func open(_ drawn: Drawn) -> some View {
        if let content = drawn.content, drawn.request.isSupported {
            if drawn.request.canApprove {
                // Before the agent says anything: how grave it is, in cylinder's words.
                Stake(drawn: drawn, content: content)
                Speech(content)
                Asked(inbox: inbox, card: card, drawn: drawn, content: content)
                RequestTerms(inbox: inbox, card: card, drawn: drawn, content: content)
            } else {
                ReadOnly(drawn: drawn, content: content)
            }
        } else {
            DenyOnlyText(request: drawn.request)
        }
    }
}

// MARK: - What a yes gives

/// Strong or not, the widest access, and how long there is to answer.
private struct Stake: View {
    let drawn: Drawn
    let content: RequestContent

    var body: some View {
        Live(every: 5) { now in
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                if drawn.request.isDangerous {
                    Sign()
                    Text(verbatim: Words.title(drawn.request)).font(Letters.smallStrong).foregroundStyle(Ink.care)
                }
                Text(verbatim: Words.access(content.highestAccess)).font(Letters.small)
                    .foregroundStyle(drawn.request.isDangerous ? Ink.care : Ink.quiet)
                Spacer(minLength: 0)
                if content.expiresAt.timeIntervalSince(now) < Choices.saysTimeBelow {
                    Text(verbatim: Wording.timeLeft(until: content.expiresAt, now: now)).font(Letters.small).monospacedDigit().foregroundStyle(Ink.quiet)
                }
            }
            .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
        }
    }
}

private struct Asked: View {
    let inbox: Inbox
    let card: Card
    let drawn: Drawn
    let content: RequestContent

    var body: some View {
        VStack(alignment: .leading, spacing: drawn.hasTicks || drawn.own.count == 1 ? Space.xs : Space.m) {
            Text(verbatim: Words.whatAYesDoes(drawn, content)).font(Letters.small).foregroundStyle(Ink.quiet)
            ForEach(drawn.own.filter { !comesAnyway($0) }, id: \.self) { position in
                if drawn.hasTicks {
                    TickLine(inbox: inbox, card: card, drawn: drawn, position: position, thing: content.capabilities[position])
                } else {
                    ThingText(thing: content.capabilities[position], isOnlyOne: drawn.own.count == 1)
                }
            }
            ForEach(drawn.own.filter(comesAnyway), id: \.self) { position in
                Text(verbatim: "Your rules allow this anyway: \(content.capabilities[position].text)")
                    .font(Letters.small).foregroundStyle(Ink.quiet).unhyphenated().whole()
            }
            ForEach(included, id: \.self) { position in
                let isRefused = isGiving && drawn.answer.refused.contains(position)
                Text(verbatim: "\(isRefused ? "Refused with it" : "Always included"): \(content.capabilities[position].text)")
                    .font(Letters.small).foregroundStyle(Ink.quiet).unhyphenated().whole()
            }
            if drawn.answer.worksAsApp { care("Its pushes and pull requests will appear under the name of the box's App, not yours.") }
            ForEach(Words.moreRisks(content)) { care($0.text) }
        }
    }

    /// Nothing to pick among those that have a tick: only what is automatic has none there.
    private func comesAnyway(_ position: Int) -> Bool { drawn.hasTicks && !drawn.request.tickable.contains(position) }
    private var included: [Int] { (drawn.request.partial?.included ?? []).sorted() }
    /// A yes now would give something, so what has no tick is refused.
    private var isGiving: Bool { drawn.isPartial && drawn.request.partial != nil && card.decision?.readiness != .nothingAllowed }

    private func care(_ text: String) -> some View {
        Text(verbatim: text).font(Letters.small).foregroundStyle(Ink.care).unhyphenated().whole()
    }
}

/// The name of one thing, and below it only what is special about it.
private struct ThingText: View {
    let thing: RequestedCapability
    let isOnlyOne: Bool
    var isRefused = false

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(verbatim: thing.text).font(Letters.strong).unhyphenated()
                .foregroundStyle(isRefused ? AnyShapeStyle(Ink.quiet) : AnyShapeStyle(.primary))
            if let beside = Words.beside(thing, isOnlyOne: isOnlyOne) {
                // Both are always there, so that a tick moves nothing under the pointer.
                ZStack(alignment: .topLeading) {
                    Text(verbatim: beside.text).foregroundStyle(beside.isCare ? Ink.care : Ink.quiet)
                        .opacity(isRefused ? 0 : 1).accessibilityHidden(isRefused)
                    Text("Will be refused.").foregroundStyle(Ink.quiet).opacity(isRefused ? 1 : 0).accessibilityHidden(!isRefused)
                }
                .font(Letters.small)
            }
        }
        .multilineTextAlignment(.leading).whole()
        .accessibilityElement(children: .combine)
    }
}

/// A thing he may allow or refuse: the whole line is the target.
private struct TickLine: View {
    let inbox: Inbox
    let card: Card
    let drawn: Drawn
    let position: Int
    let thing: RequestedCapability
    @State private var isPointedAt = false

    var body: some View {
        let isTicked = drawn.ticks.contains(position)
        let isGiving = drawn.request.partial != nil && card.decision?.readiness != .nothingAllowed && drawn.answer.ticked > 0
        Button { inbox.tick(position, of: card) } label: {
            HStack(alignment: .firstTextBaseline, spacing: Space.m) {
                Image(systemName: isTicked ? "checkmark.circle.fill" : "circle").font(.system(size: Size.tick - 1))
                    .foregroundStyle(isTicked ? Ink.yes : Ink.quiet).contentTransition(.symbolEffect(.replace))
                    .frame(width: Size.tick)
                ThingText(thing: thing, isOnlyOne: drawn.own.count == 1, isRefused: !isTicked && isGiving)
                Spacer(minLength: 0)
            }
            .padding(.vertical, Space.s).frame(minHeight: Size.answer)
            .background {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(card.showsMissing && !isTicked ? AnyShapeStyle(Ink.careTint) : AnyShapeStyle(.primary.opacity(isPointedAt ? 0.05 : 0)))
                    .padding(.horizontal, -Space.m)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).onHover { isPointedAt = $0 }
        .accessibilityAddTraits(.isToggle).accessibilityValue(isTicked ? "ticked" : "not ticked")
    }
}

// MARK: - How long, where, and what speaks against it

/// What stands at the end of the page only after a click there. The page scrolls to it.
enum DetailPart { case exact, note }

extension EnvironmentValues {
    @Entry var showDetails: (DetailPart) -> Void = { _ in }
}

private struct RequestTerms: View {
    let inbox: Inbox
    @Bindable var card: Card
    let drawn: Drawn
    let content: RequestContent
    @State private var writes = false
    @FocusState private var isWriting: Bool
    @Environment(\.showDetails) private var showDetails

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            if let offer = drawn.request.scopes { scope(offer) }
            Paragraph(sentences: Words.paragraph(drawn, card.lifetime))
            details
        }
    }

    @ViewBuilder private func scope(_ offer: ScopeOffer) -> some View {
        // Whatever he has to pick stays there afterwards, so that a pick moves nothing under the pointer.
        if offer.choices.count > 1 || offer.preselected == nil {
            Segments(
                choices: offer.choices.map { ($0, Wording.scope($0)) }, picked: drawn.scope,
                asksForLook: card.showsMissing && drawn.scope == nil
            ) { inbox.pick($0, of: card) }
            .padding(.bottom, Space.xs)
        }
        if let run = Words.run(drawn) { Text(verbatim: run).font(Letters.small).foregroundStyle(Ink.quiet).whole() }
    }

    /// Only for who asks for it: a shorter time, the permissions as the box will check them, and a note.
    @ViewBuilder private var details: some View {
        let offers = drawn.request.lifetimes(for: drawn.scope)
        HStack(spacing: Space.xs) {
            if !offers.isEmpty {
                Menu {
                    Picker("At most", selection: $card.lifetime) {
                        Text("As asked").tag(Duration?.none)
                        ForEach(offers.reversed(), id: \.self) { Text(Wording.span($0)).tag(Duration?.some($0)) }
                    }
                } label: {
                    word(card.lifetime == nil ? "Shorten" : "Shortened")
                }
                .menuStyle(.button).menuIndicator(.hidden).buttonStyle(Quiet())
                .accessibilityLabel("Shorten the time")
            }
            Button {
                withAnimation(inbox.change) { card.showsExact.toggle() }
                if card.showsExact { showDetails(.exact) }
            } label: {
                word(card.showsExact ? "Hide exact permissions" : "Exact permissions")
            }
            .buttonStyle(Quiet())
            if !writes, card.note.isEmpty {
                Button {
                    writes = true
                    Task {
                        isWriting = true
                        showDetails(.note)
                    }
                } label: { word("Add a note") }.buttonStyle(Quiet())
            }
        }
        // Their words begin where the paragraph does; the field under the pointer reaches beyond it.
        .padding(.leading, -Space.m).id(DetailPart.exact)
        if card.showsExact { ExactDetails(request: drawn.request, content: content).font(Letters.small) }
        if writes || !card.note.isEmpty {
            NoteField(inbox: inbox, note: $card.note, isWriting: $isWriting).padding(.bottom, Space.s).id(DetailPart.note)
        }
    }

    private func word(_ text: String) -> some View { Text(verbatim: text).font(Letters.small).foregroundStyle(Ink.quiet) }
}

/// Cylinder's facts in one paragraph: what matters first in black, what speaks against it in orange.
private struct Paragraph: View {
    let sentences: [Words.Sentence]
    var body: some View {
        sentences.enumerated().reduce(Text("")) { text, next in
            let ink = next.element.isCare ? AnyShapeStyle(Ink.care) : next.offset == 0 ? AnyShapeStyle(.primary) : AnyShapeStyle(Ink.quiet)
            let sentence = Text(verbatim: next.element.text).foregroundStyle(ink)
            return next.offset == 0 ? sentence : Text("\(text) \(sentence)")
        }
        .font(Letters.plain).lineSpacing(3).whole()
    }
}

/// One line that goes with an answer. The agent reads it.
struct NoteField: View {
    let inbox: Inbox
    @Binding var note: String
    var isWriting: FocusState<Bool>.Binding

    var body: some View {
        TextField("The agent reads this", text: $note, axis: .vertical).textFieldStyle(.plain).font(Letters.plain).lineLimit(1...4)
            .accessibilityLabel("Note for the agent")
            .focused(isWriting)
            .onChange(of: note) { note = NoteText.clean(note) }
            // The keys are his words now, and no answers.
            .onChange(of: isWriting.wrappedValue, initial: true) { inbox.isTyping = isWriting.wrappedValue }
            .onDisappear { inbox.isTyping = false }
            .padding(.horizontal, Space.l).padding(.vertical, Space.m)
            .background(Ink.speech, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

// MARK: - Nothing to decide, or only to deny

private struct ReadOnly: View {
    let drawn: Drawn
    let content: RequestContent

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text("It asked for:").font(Letters.small).foregroundStyle(Ink.quiet)
            ForEach(drawn.own, id: \.self) { Text(verbatim: content.capabilities[$0].text).font(Letters.plain).unhyphenated().whole() }
        }
        Speech(content)
    }
}

private struct DenyOnlyText: View {
    let request: RequestModel
    @State private var showsSigned = false

    var body: some View {
        let message = request.verifiedContent == nil ? Wording.notVerified(request.failure) : Wording.updateToDecide
        VStack(alignment: .leading, spacing: Space.s) {
            HStack(spacing: Space.s) {
                Sign()
                Text("It can only be denied").font(Letters.smallStrong).foregroundStyle(Ink.care)
            }
            Text(verbatim: message.title).font(Letters.title).accessibilityAddTraits(.isHeader)
            Text(verbatim: (message.lines + ["Your hub says it came from \(request.box)."]).joined(separator: " "))
                .font(Letters.plain).lineSpacing(3).foregroundStyle(Ink.quiet)
            Button { showsSigned = true } label: { Text("Show what arrived").font(Letters.small).foregroundStyle(Ink.quiet) }
                .buttonStyle(Quiet()).padding(.leading, -Space.m)
        }
        .whole()
        .sheet(isPresented: $showsSigned) { SignedRequestView(request: request) }
    }
}

// MARK: - The two answers

/// No on the left, yes on the right, as on the iPhone. "Cancel" takes the place of the no, Touch ID that of the
/// yes. Above them a line of its own says why a yes did not happen; it is always there, so nothing moves.
private struct AnswerBar: View {
    let inbox: Inbox
    let card: Card

    private var block: Block? { card.blockOfNo(inbox.session.connection) }
    /// Also while it is still loaded: the answers are in their places, and cannot be used yet.
    private var canBeOpen: Bool { card.stand == .open || card.stand == .loading }
    private var said: String? {
        if let cutOff = Words.cutOff(block) { return cutOff }
        if card.showsMissing, card.strainedBy == .tooSoon { return Words.held(.tooSoon, card.request) }
        return card.said
    }

    var body: some View {
        VStack(spacing: Space.s) {
            Text(verbatim: said ?? " ").font(Letters.small).foregroundStyle(Ink.care).lineLimit(1).minimumScaleFactor(0.8)
                .frame(maxWidth: .infinity, alignment: .trailing)
                .accessibilityHidden(said == nil)
            HStack(spacing: 0) {
                left
                Spacer(minLength: Size.page)
                right
            }
            .frame(minHeight: Size.answer)
        }
        .padding(.horizontal, Size.page).padding(.top, Space.xs).padding(.bottom, Size.page)
    }

    @ViewBuilder private var left: some View {
        if card.motion == .asking {
            if card.stand == .open, !card.wasApprovedHere {
                Button("Cancel") { inbox.cancel() }.buttonStyle(AnswerStyle(side: .left)).disabled(card.decision?.isSending == true)
            }
        } else if canBeOpen, card.request?.canDeny == true {
            Button("Deny") { inbox.deny() }.buttonStyle(AnswerStyle(side: .left)).disabled(block != nil)
        }
    }

    @ViewBuilder private var right: some View {
        if card.motion == .asking {
            AskedNow(isStill: inbox.reduceMotion, step: card.wasApprovedHere ? .done(done) : card.decision?.isSending == true || card.stand != .open ? .sending : .asking)
        } else if inbox.hasNothingToDecide(card) {
            Button(inbox.waiting.contains { $0 !== card } ? "Next" : "Done") { inbox.next() }.buttonStyle(AnswerStyle(side: .right))
        } else if case .notDelivered = card.stand {
            Button("Send again") { inbox.sendAgain() }.buttonStyle(AnswerStyle(side: .right))
        } else if canBeOpen, card.request?.canApprove == true {
            yes
        }
    }

    private var done: String { card.stand == .waitingForBox ? "Sent" : Words.done(card.drawn) }

    private var yes: some View {
        let missing = Words.missing(card.decision?.readiness), isUnread = inbox.isRead == false
        let isReady = !isUnread && missing == nil
        return Button { inbox.approve() } label: {
            HStack(spacing: Space.s) {
                if isReady { Image(systemName: PresenceSymbol.name).accessibilityHidden(true) }
                // From one request to the next: never two words on top of each other.
                Text(verbatim: isUnread ? "Read on" : missing ?? Words.yes(card.drawn)).contentTransition(.identity)
                if isUnread { Image(systemName: "arrow.down").accessibilityHidden(true) }
            }
            .opacity(isReady || isUnread ? 1 : 0.6)
        }
        .buttonStyle(AnswerStyle(side: .right, isYes: isReady && block == nil)).disabled(block != nil)
    }
}

/// In the place of the yes, and no button: macOS shows its own prompt for the finger.
private struct AskedNow: View {
    enum Step: Equatable { case asking, sending, done(String) }
    let isStill: Bool
    let step: Step

    private var text: String {
        switch step {
        case .asking: PresenceSymbol.word
        case .sending: "Sending…"
        case .done(let text): text
        }
    }

    var body: some View {
        HStack(spacing: Space.s) {
            Image(systemName: step == .asking ? PresenceSymbol.name : step == .sending ? "paperplane" : "checkmark")
                .font(Letters.title).foregroundStyle(Ink.yes)
                .symbolEffect(.pulse, isActive: step == .asking && !isStill).accessibilityHidden(true)
            Text(verbatim: text).font(Letters.strong)
        }
        .frame(width: Size.yes, height: Size.answer)
        .background(Ink.quiet.opacity(0.08), in: Capsule())
        .accessibilityElement(children: .combine)
        .onChange(of: step, initial: true) { AccessibilityNotification.Announcement(text).post() }
    }
}

// MARK: - The note for a no

/// In the place of the request, with its two answers where the others were. Its time stands still.
struct NotePage: View {
    let inbox: Inbox
    let outcome: Outcome
    @FocusState private var isWriting: Bool
    private let quick = ["Ask for less.", "Not now, ask again later.", "Do it without this access."]

    var body: some View {
        @Bindable var card = outcome.card
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: Space.xs) {
                Text("Denied. Why?").font(Letters.title).accessibilityAddTraits(.isHeader)
                Text(verbatim: Words.line(card.drawn).what).font(Letters.small).foregroundStyle(Ink.quiet).unhyphenated().whole()
            }
            .padding(.horizontal, Size.page).padding(.top, Size.head)
            NoteField(inbox: inbox, note: $card.note, isWriting: $isWriting).onSubmit { inbox.send(note: card.note) }
                .padding(.horizontal, Size.page).padding(.vertical, Space.l)
            ForEach(quick, id: \.self) { text in
                Button { inbox.send(note: text) } label: { Text(verbatim: text).font(Letters.plain) }.buttonStyle(LineField())
            }
            Spacer(minLength: 0)
            HStack(spacing: 0) {
                Button("No note") { inbox.send(note: "") }.buttonStyle(AnswerStyle(side: .left))
                Spacer(minLength: Size.page)
                Button("Send") { inbox.send(note: card.note) }.buttonStyle(AnswerStyle(side: .right))
                    .disabled(NoteText.toSend(card.note) == nil)
            }
            .padding(.horizontal, Size.page).padding(.bottom, Size.page)
        }
        .onAppear { isWriting = true }
    }
}
#endif

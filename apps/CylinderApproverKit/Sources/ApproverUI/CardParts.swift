// The parts of a request. Both apps use the first ones; from `StatusLine` on some are only on the iPhone's card.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// What an agent wrote. Only an agent's words stand in a speech bubble, and nothing of cylinder's does;
/// who speaks is under the tail.
struct Speech: View {
    let what: AgentText?
    let why: AgentText?
    var command: AgentCommand?
    let speaker: String
    var isSmall = false

    #if os(macOS)
    // Never bold: on the Mac cylinder's words stand above it, and they lead.
    private var whatFont: Font { Letters.plain }
    private var whyFont: Font { Letters.plain }
    private var whyTone: AnyShapeStyle { AnyShapeStyle(what == nil ? AnyShapeStyle(.primary) : AnyShapeStyle(Ink.quiet)) }
    #else
    private var whatFont: Font { isSmall ? Letters.plain : Letters.title }
    private var whyFont: Font { isSmall ? Letters.small : Letters.plain }
    private var whyTone: AnyShapeStyle { AnyShapeStyle(.primary) }
    #endif

    var body: some View {
        VStack(alignment: .leading, spacing: isSmall ? Space.xs : Space.s) {
            VStack(alignment: .leading, spacing: Space.s) {
                if let what { Text(verbatim: what.description).font(whatFont).whole() }
                if let why { Text(verbatim: why.description).font(whyFont).foregroundStyle(whyTone).whole() }
                if let command {
                    VStack(alignment: .leading, spacing: Space.xs) {
                        Text("Command:").font(Letters.small)
                        Text(verbatim: "\u{2066}\(command.text)\u{2069}").font(Letters.exact).unhyphenated().whole()
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(isSmall ? Space.s + Space.xs : Space.m)
            .padding(.bottom, SpeechShape.tail)
            .background(Ink.speech, in: SpeechShape())
            // On the edge of the words above it: it belongs to them.
            Text(verbatim: speaker).font(Letters.small).foregroundStyle(Ink.quiet).whole()
                .padding(.leading, isSmall ? Space.s + Space.xs : Space.m)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
    }

    private var spoken: String {
        let words = [what?.description, why?.description, command.map { "Its command: \($0.text)" }].compactMap { $0 }
        return "An agent says: “\(words.joined(separator: " "))” \(speaker)"
    }
}

extension Speech {
    init(_ content: RequestContent) {
        self.init(
            what: content.explanation.what, why: content.explanation.why, command: content.command,
            speaker: "\(content.requester.claimedJob.quoted) says this. Not checked.")
    }
}

/// Strong or not, what is at stake, and how long the request still waits. Always in view.
struct StatusLine: View {
    let card: Card
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            if typeSize.isAccessibilitySize {
                title
                time
            } else {
                HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                    title
                    Spacer(minLength: 0)
                    time
                }
            }
            if card.stand == .open, let drawn = card.drawn, drawn.content != nil, drawn.request.isSupported {
                Text(verbatim: Words.stake(drawn, card.lifetime)).font(Letters.small).whole()
                    .foregroundStyle(drawn.request.isDangerous ? AnyShapeStyle(Ink.care) : AnyShapeStyle(Ink.quiet))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private var title: some View {
        let text = Words.title(card.request)
        if card.content != nil, card.request?.isDangerous == true {
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                Image(systemName: "exclamationmark.triangle.fill").accessibilityLabel("Warning")
                Text(verbatim: text).whole()
            }
            .font(Letters.strong).foregroundStyle(Ink.care)
        } else {
            Text(verbatim: text).font(Letters.strong)
        }
    }

    @ViewBuilder private var time: some View {
        if card.stand == .open, let end = card.content?.expiresAt { Waits(end: end) }
    }
}

struct Waits: View {
    let end: Date
    var body: some View {
        Live(every: 1) { now in
            let isSoon = end.timeIntervalSince(now) < 10 * 60
            Text(verbatim: Wording.timeLeft(until: end, now: now))
                .font(isSoon ? Letters.smallStrong : Letters.small).monospacedDigit()
                .foregroundStyle(isSoon ? AnyShapeStyle(Ink.care) : AnyShapeStyle(Ink.quiet))
        }
    }
}

/// A line of a card: a mark in its column, and the text behind it.
struct Line<Content: View>: View {
    let symbol: String
    var tone = AnyShapeStyle(Ink.quiet)
    var isLarge = false
    @ViewBuilder let content: Content
    @ScaledMetric(relativeTo: .body) private var width = Space.mark

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.m) {
            Image(systemName: symbol)
                .font(isLarge ? Letters.title : Letters.small)
                .foregroundStyle(tone)
                .contentTransition(.symbolEffect(.replace))
                .frame(width: min(width, 48))
                .accessibilityHidden(true)
            content.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Something of cylinder's or this app's that has to be read before the rest.
struct CareNote<Actions: View>: View {
    let message: Message
    @ViewBuilder let actions: Actions
    @Environment(\.isFlat) private var isFlat

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                Image(systemName: message.symbol).foregroundStyle(message.look == .danger ? Ink.no : Ink.care)
                    .font(isFlat ? Letters.strong : nil)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: message.title).font(Letters.strong)
                    ForEach(message.lines, id: \.self) { Text(verbatim: $0).font(Letters.small) }
                    if let command = message.command {
                        Text(verbatim: command).font(Letters.exact).unhyphenated().textSelection(.enabled)
                    }
                }
                .whole()
            }
            .accessibilityElement(children: .combine)
            if Actions.self != EmptyView.self { buttons }
        }
        .padding(isFlat ? 0 : Space.m)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(isFlat ? AnyShapeStyle(.clear) : AnyShapeStyle(Ink.careTint), in: RoundedRectangle(cornerRadius: Corner.inner, style: .continuous))
    }

    @ViewBuilder private var buttons: some View {
        #if os(macOS)
        if isFlat {
            HStack(spacing: Space.s) { actions }.font(Letters.smallStrong).buttonStyle(Quiet(hasField: true))
                .padding(.leading, Space.l + Space.xs)
        } else {
            plainButtons
        }
        #else
        plainButtons
        #endif
    }

    private var plainButtons: some View {
        FlexRow(spacing: Space.l) { actions }
            .font(Letters.smallStrong).buttonStyle(.plain)
            .padding(.leading, Space.l + Space.xs)
    }
}

extension CareNote where Actions == EmptyView {
    init(message: Message) { self.init(message: message) { EmptyView() } }
}

/// One thing the agent may do, in cylinder's words.
struct Thing: View {
    enum State {
        /// Nothing to pick: it is what a yes gives.
        case plain
        /// He has not ticked anything yet.
        case open
        case allowed
        /// Something else is ticked, so a yes now refuses this one.
        case refused
        /// It comes along with others of its resource.
        case included
        /// The last of the others is refused, and this one with it.
        case includedRefused
    }
    let capability: RequestedCapability
    let state: State
    /// Nothing was ticked when the card was pulled.
    var asksForLook = false

    private var hasTick: Bool { state == .open || state == .allowed || state == .refused }

    private var symbol: String {
        switch state {
        case .plain: capability.access.symbol
        case .open, .refused: "circle"
        case .allowed: "checkmark.circle.fill"
        case .included: "checkmark"
        case .includedRefused: "xmark"
        }
    }

    private var tone: AnyShapeStyle {
        switch state {
        case .open: AnyShapeStyle(Ink.care)
        case .allowed: AnyShapeStyle(Ink.yes)
        case .plain, .refused, .included, .includedRefused: AnyShapeStyle(Ink.quiet)
        }
    }

    private var note: (text: String, tone: AnyShapeStyle) {
        switch state {
        case .refused, .includedRefused: ("Will be refused.", AnyShapeStyle(Ink.no))
        case .included: ("Always included.", AnyShapeStyle(Ink.quiet))
        default:
            (Words.risk(capability), Words.needsCare(capability) ? AnyShapeStyle(Ink.care) : AnyShapeStyle(Ink.quiet))
        }
    }

    private var isQuiet: Bool { state == .refused || state == .includedRefused }

    var body: some View {
        Line(symbol: symbol, tone: tone, isLarge: hasTick) {
            VStack(alignment: .leading, spacing: Space.xs) {
                Text(verbatim: capability.text).unhyphenated()
                    .font(state == .included || state == .includedRefused ? Letters.plain : Letters.strong)
                    .foregroundStyle(isQuiet ? AnyShapeStyle(Ink.quiet) : AnyShapeStyle(.primary))
                Text(verbatim: note.text).font(Letters.small).foregroundStyle(note.tone).contentTransition(.opacity)
            }
            .multilineTextAlignment(.leading)
            .whole()
        }
        .padding(.vertical, Space.s)
        .background {
            RoundedRectangle(cornerRadius: Corner.inner, style: .continuous).fill(Ink.careTint)
                .padding(.horizontal, -Space.s).opacity(asksForLook ? 1 : 0)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// What he allows and what he refuses.
struct Things: View {
    let card: Card
    let drawn: Drawn
    let content: RequestContent
    /// `nil`: only to read.
    let tick: ((Int) -> Void)?

    private var hasTicks: Bool { tick != nil && drawn.hasTicks }
    private var isPart: Bool { drawn.request.partial != nil }

    private var head: String {
        guard tick != nil else { return "It asked for:" }
        guard hasTicks else {
            return content.capabilities.count > 1 && !isPart ? "A yes lets it do all of this:" : "A yes lets it:"
        }
        if !isPart { return "Tick each one. It is all or nothing:" }
        return drawn.answer.tickable > 1 ? "Tick what you allow, the rest is refused:" : "Tick to allow:"
    }

    /// Of one with a tick: whether a yes now would do something, so that a missing tick is a refusal.
    private var givesSomething: Bool { isPart && !drawn.ticks.isEmpty && !isNothing }
    private var isNothing: Bool {
        switch card.decision?.readiness {
        case .nothingAllowed?: true
        default: false
        }
    }

    private func state(_ position: Int) -> Thing.State {
        if hasTicks, drawn.request.tickable.contains(position) {
            return drawn.ticks.contains(position) ? .allowed : givesSomething ? .refused : .open
        }
        guard tick != nil, drawn.request.partial?.included.contains(position) == true else { return .plain }
        return drawn.answer.refused.contains(position) && givesSomething ? .includedRefused : .included
    }

    var body: some View {
        let positions = Array(content.capabilities.indices)
        let included = drawn.request.partial?.included ?? []
        VStack(alignment: .leading, spacing: 0) {
            Text(head).font(Letters.small).foregroundStyle(Ink.quiet).whole()
                .accessibilityAddTraits(.isHeader)
            ForEach(positions.filter { !included.contains($0) }, id: \.self) { thing($0) }
            if tick != nil, drawn.answer.worksAsApp {
                Line(symbol: "person.crop.circle.badge.questionmark", tone: AnyShapeStyle(Ink.care)) {
                    Text("Its pushes and pull requests will appear under the name of the box's App, not yours.")
                        .font(Letters.small).whole()
                }
                .padding(.vertical, Space.s)
            }
            // What comes along by itself stands last.
            ForEach(positions.filter(included.contains), id: \.self) { thing($0) }
            ForEach(Words.moreRisks(content)) { risk in
                Line(symbol: "exclamationmark.triangle.fill", tone: AnyShapeStyle(Ink.care)) {
                    Text(verbatim: risk.text).font(Letters.small).unhyphenated().whole()
                }
                .padding(.vertical, Space.s)
                .accessibilityElement(children: .combine)
            }
        }
    }

    @ViewBuilder private func thing(_ position: Int) -> some View {
        let state = state(position)
        if let tick, state == .open || state == .allowed || state == .refused {
            Button { tick(position) } label: {
                Thing(
                    capability: content.capabilities[position], state: state,
                    asksForLook: card.showsMissing && state == .open)
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(.isToggle)
            .accessibilityValue(state == .allowed ? "ticked" : "not ticked")
        } else {
            Thing(capability: content.capabilities[position], state: state)
        }
    }
}

/// How long it would last, with what he may change about it, where it runs, and the exact strings.
struct Terms: View {
    let deck: Deck
    let card: Card
    let drawn: Drawn
    let content: RequestContent
    /// It can be answered, so something can be set.
    let isEditable: Bool
    @State private var writes = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if let offer = drawn.request.scopes { scope(offer) }
            if content.grant != nil {
                Line(symbol: "clock") {
                    FlexRow(spacing: Space.m) {
                        Text(verbatim: Words.ends(drawn, card.lifetime)).contentTransition(.opacity).whole()
                        if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                        shorten
                    }
                }
            }
            Line(symbol: "desktopcomputer") {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: Words.seen(drawn.request))
                    if content.requester.parentGrant != nil { Text("It has access already and asks for more.") }
                    if drawn.request.boxIsEnforced == false {
                        Text("Agents there could do this without asking.").foregroundStyle(Ink.care)
                    }
                }
                .whole()
            }
            .accessibilityElement(children: .combine)
            if isEditable, content.tier == .word {
                Line(symbol: "person.2") { Text("Your orchestrator may answer this too. The first answer counts.").whole() }
            }
            if isEditable { note }
            exact
        }
        .font(Letters.small)
        .sheet(isPresented: $writes) { NoteSheet(note: Bindable(card).note, title: "Note for the agent", send: "Done") }
    }

    // MARK: One run, or as long as the job

    @ViewBuilder private func scope(_ offer: ScopeOffer) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            if isEditable, offer.choices.count > 1 || drawn.scope == nil {
                if typeSize.isAccessibilitySize || offer.choices.count == 1 {
                    // The system's picker cuts the words when they are very large, and with a single choice it
                    // would look as if it were taken.
                    ForEach(offer.choices, id: \.self) { choice in
                        let isPicked = choice == drawn.scope
                        Button { deck.pick(choice, of: card) } label: {
                            Line(
                                symbol: isPicked ? "checkmark.circle.fill" : "circle",
                                tone: isPicked ? AnyShapeStyle(Ink.yes) : AnyShapeStyle(Ink.care), isLarge: true
                            ) { Text(Wording.scope(choice)).font(Letters.strong).whole() }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(isPicked ? .isSelected : [])
                    }
                } else {
                    Picker("How long", selection: Binding { drawn.scope } set: { if let new = $0 { deck.pick(new, of: card) } }) {
                        ForEach(offer.choices, id: \.self) { Text(Wording.scope($0)).tag(GrantScope?.some($0)) }
                    }
                    .pickerStyle(.segmented).labelsHidden()
                }
            } else if let scope = drawn.scope {
                Text(Wording.scope(scope)).font(Letters.strong).whole()
            }
            Group {
                if content.command == nil { Text("The agent picks what it runs.") }
                Text(Wording.unchecked(drawn.scope, isEnforced: drawn.request.boxIsEnforced))
                if isEditable, !offer.isSent { Text("Your hub is older and can only pass on one run.") }
            }
            .foregroundStyle(Ink.quiet).whole()
        }
    }

    @ViewBuilder private var shorten: some View {
        let offers = isEditable ? drawn.request.lifetimes(for: drawn.scope) : []
        if !offers.isEmpty {
            Menu {
                Picker("At most", selection: Binding { card.lifetime } set: { card.lifetime = $0 }) {
                    Text("As asked").tag(Duration?.none)
                    ForEach(offers.reversed(), id: \.self) { Text(Wording.span($0)).tag(Duration?.some($0)) }
                }
            } label: {
                Text(card.lifetime == nil ? "Shorten" : "Shortened").font(Letters.smallStrong)
                    // A finger needs 44 points, the eye does not.
                    .padding(.vertical, 12).padding(.leading, Space.s).contentShape(Rectangle())
            }
            .menuStyle(.button).buttonStyle(.plain)
            .fixedSize()
            .padding(.vertical, -12)
            .accessibilityLabel("Shorten the time")
        }
    }

    private var note: some View {
        Button { writes = true } label: {
            Line(symbol: "square.and.pencil") {
                if let text = NoteText.toSend(card.note) {
                    Text(verbatim: "Your note: \(text)").whole()
                } else {
                    Text("Add a note for the agent").whole()
                }
            }
            .padding(.vertical, Space.xs).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.vertical, -Space.xs)
    }

    // MARK: Exactly

    private var exact: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Button {
                withAnimation(.snappy) { card.showsExact.toggle() }
            } label: {
                Line(symbol: card.showsExact ? "chevron.down" : "chevron.right") { Text("Exact permissions").whole() }
                    .padding(.vertical, Space.xs).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.vertical, -Space.xs)
            .accessibilityValue(card.showsExact ? "open" : "closed")
            if card.showsExact {
                ExactDetails(request: drawn.request, content: content)
                    .padding(.leading, Space.mark + Space.m)
            }
        }
    }
}

/// The permissions as the box will check them, cylinder's own lines about them, and the signed bytes.
struct ExactDetails: View {
    let request: RequestModel
    let content: RequestContent
    @State private var showsSigned = false

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            ForEach(Array(content.capabilities.enumerated()), id: \.offset) { _, capability in
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: capability.capability).font(Letters.exact).unhyphenated().textSelection(.enabled)
                    Text(verbatim: Wording.tier(capability.verdict)).foregroundStyle(Ink.quiet)
                }
                .whole()
            }
            ForEach(content.risks) { Text(verbatim: "cylinder: \($0.text)").foregroundStyle(Ink.quiet).unhyphenated().whole() }
            if let mode = content.grant?.mode { Text(verbatim: "Mode: \(mode)").foregroundStyle(Ink.quiet) }
            Button("Signed request") { showsSigned = true }.buttonStyle(.plain).font(Letters.smallStrong)
                .padding(.vertical, Space.xs)
        }
        .sheet(isPresented: $showsSigned) { SignedRequestView(request: request) }
    }
}

/// For a request that can only be denied: none of what it says, and why.
struct DenyOnly: View {
    let request: RequestModel
    @State private var showsSigned = false

    private var message: Message {
        request.verifiedContent == nil ? Wording.notVerified(request.failure) : Wording.updateToDecide
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Image(systemName: message.symbol).font(Letters.large)
                .foregroundStyle(request.verifiedContent == nil ? Ink.no : Ink.care).accessibilityHidden(true)
            Text(message.title).font(Letters.title)
            ForEach(message.lines, id: \.self) { Text($0).font(Letters.plain).foregroundStyle(Ink.quiet) }
            Text(verbatim: "Your hub says it came from \(request.box).").font(Letters.plain).foregroundStyle(Ink.quiet)
            Button("Show what arrived") { showsSigned = true }
                .buttonStyle(.plain).font(Letters.smallStrong).padding(.vertical, Space.s)
        }
        .whole()
        .frame(maxWidth: .infinity, alignment: .leading)
        .sheet(isPresented: $showsSigned) { SignedRequestView(request: request) }
    }
}

/// How a request ended, or where its answer is.
struct OverPart: View {
    let message: Message
    var reason: AgentText?

    private var tone: Ink {
        switch message.look {
        case .good: .yes
        case .neutral: .quiet
        case .caution: .care
        case .danger: .no
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Image(systemName: message.symbol).font(Letters.large).foregroundStyle(tone).accessibilityHidden(true)
            Text(verbatim: message.title).font(Letters.title).accessibilityAddTraits(.isHeader)
            ForEach(message.lines, id: \.self) { Text(verbatim: $0).font(Letters.plain).foregroundStyle(Ink.quiet) }
            if let command = message.command {
                Text(verbatim: command).font(Letters.exact).unhyphenated().textSelection(.enabled)
            }
            if let reason {
                Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.")
                    .padding(.top, Space.s)
            }
        }
        .whole()
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The time that is left to change his mind.
struct Drain: View {
    let from: Date
    let until: Date
    var isHeld = false
    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: isHeld)) { timeline in
            let whole = max(0.1, until.timeIntervalSince(from))
            Circle()
                .trim(from: 0, to: max(0, until.timeIntervalSince(timeline.date) / whole))
                .stroke(.primary, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .frame(width: 14, height: 14)
        }
        .accessibilityHidden(true)
    }
}

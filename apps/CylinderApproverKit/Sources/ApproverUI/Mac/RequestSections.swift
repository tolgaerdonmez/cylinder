#if os(macOS)
// The parts of an opened request, in the order `RequestPlan` gives.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The band over a dangerous request. An opaque fill, so its contrast never depends on what is behind it.
struct DangerBand: View {
    let content: RequestContent
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        HStack(alignment: typeSize.isAccessibilitySize ? .top : .center, spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill").font(.title2).accessibilityLabel("Warning")
            FlexRow(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("\(Wording.dangerName(content.tier)) approval").font(.headline)
                    Text(verbatim: Wording.danger(content)).font(.subheadline)
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                TimeLeft(end: content.expiresAt, onDanger: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .foregroundStyle(.white)
        .padding(.horizontal, Metrics.pad).padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background { Rectangle().fill(Tone.dangerFill) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// The first letter of the name. Only a letter: a symbol here would look like ours.
struct Avatar: View {
    let name: AgentText?
    var isWaiting = false
    private var letter: String? {
        name?.description.first { $0.isLetter }.map { String($0).uppercased() }
    }

    var body: some View {
        ZStack {
            Circle().fill(isWaiting ? AnyShapeStyle(.tint) : AnyShapeStyle(.fill.secondary))
            Group {
                if let letter { Text(verbatim: letter) } else { Image(systemName: "person.fill") }
            }
            .font(.system(size: Metrics.avatar * 0.44, weight: .semibold, design: .serif))
            .foregroundStyle(isWaiting ? AnyShapeStyle(.white) : AnyShapeStyle(.secondary))
        }
        .frame(width: Metrics.avatar, height: Metrics.avatar)
        .accessibilityHidden(true)
    }
}

/// Who asks. What the agent says about itself and what the box saw stand on lines of their own.
struct RequesterSection: View {
    let request: RequestModel
    let content: RequestContent
    let showsTime: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    private var claims: Text {
        let requester = content.requester
        let role = requester.role == .orchestrator ? "orchestrator" : "job"
        guard let harness = requester.claimedHarness else {
            return Text("\(role) on \(request.box) · name given by the agent")
        }
        return Text("\(Text.agent(harness)) \(role) on \(request.box) · names given by the agent")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                if !typeSize.isAccessibilitySize { Avatar(name: content.requester.claimedJob, isWaiting: showsTime) }
                FlexRow(alignment: .top, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        AgentName(name: content.requester.claimedJob).font(.headline)
                        claims.font(.footnote).foregroundStyle(.secondary)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    if showsTime { TimeLeft(end: content.expiresAt) }
                }
            }
            .accessibilityElement(children: .combine)
            Label {
                Text(verbatim: Wording.observed(content.requester, on: request.box))
            } icon: {
                Image(systemName: "server.rack")
            }
            .font(.footnote).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            if request.boxIsEnforced == false {
                FlexRow {
                    Chip("advisory", .caution)
                    Text(verbatim: Wording.advisory(request.box))
                        .font(.footnote).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// cylinder's one line, for the top of a page and for a row.
struct FactLine: View {
    let request: RequestModel
    let content: RequestContent
    var font: Font = .subheadline
    var isOverview = false

    private var text: String {
        // How long a job's request lasts depends on the pick, which is further down.
        guard let grant = content.grant, !isOverview, request.scopes == nil else { return Wording.facts(content) }
        return Wording.facts(content) + " · up to \(Wording.span(.milliseconds(grant.maxTtlMs)))"
    }

    var body: some View {
        FlexRow {
            HStack(spacing: 6) {
                CylinderMark().font(.footnote).foregroundStyle(.secondary)
                Chip(tier: content.tier, filled: request.isDangerous)
            }
            Text(verbatim: text)
                .font(font)
                .foregroundStyle(
                    request.isDangerous
                        ? AnyShapeStyle(Tone.danger) : isOverview ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// One thing the agent may do. Plain words, how it is judged, the exact string. Never cut.
struct CapabilityRow: View {
    let capability: RequestedCapability
    /// `nil`: nothing to tick.
    var tick: Bool?
    /// Whether anything in the list has a tick, so that the texts stand under each other.
    var isInTickedList = false
    /// What becomes of it, when the owner allows only a part.
    var fate: String?

    private var isHigh: Bool { capability.verdict == .strong || capability.severity == .high || capability.access == .admin }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Group {
                if let tick {
                    Image(systemName: tick ? "checkmark.circle.fill" : "circle")
                        .font(.title2)
                        .foregroundStyle(tick ? AnyShapeStyle(Tone.danger) : AnyShapeStyle(.secondary))
                } else {
                    Image(systemName: capability.access.symbol)
                        .foregroundStyle(isHigh ? AnyShapeStyle(Tone.danger) : AnyShapeStyle(.secondary))
                }
            }
            .frame(minWidth: isInTickedList ? Metrics.icon + 4 : Metrics.icon)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: capability.text).font(.body.weight(.medium))
                    .fixedSize(horizontal: false, vertical: true)
                if let fate { Text(fate).font(.subheadline).foregroundStyle(.secondary) }
                FlowLayout {
                    Chip(tier: capability.verdict)
                    Chip(capability.access.rawValue, capability.access == .admin ? .strong : .plain)
                    ForEach(Array(capability.labels.enumerated()), id: \.offset) { Chip($1, .caution) }
                }
                if capability.text != capability.capability {
                    Text(verbatim: capability.capability)
                        .font(.caption.monospaced()).unhyphenated().foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
    }

    /// One element for VoiceOver: the words, how it is judged, then the exact string.
    var spoken: String {
        let labels = capability.labels.map { "labelled \($0)" }
        let judged = ["\(Wording.tier(capability.verdict))", "\(capability.access.rawValue) access"] + labels
        return "\(capability.text). \(fate.map { $0 + " " } ?? "")\(judged.joined(separator: ", ")). Exactly: \(capability.capability)"
    }
}

/// Over cylinder's facts, whichever comes first.
struct CheckedHead: View {
    let request: RequestModel
    let content: RequestContent
    /// While it can be answered: by whom.
    let isOpen: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Label("cylinder checked", systemImage: "cylinder.split.1x2.fill")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                Chip(tier: content.tier, filled: request.isDangerous)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            if isOpen {
                Text(Wording.whoAnswers(content.tier)).font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

struct CapabilitiesSection: View {
    let request: RequestModel
    let content: RequestContent
    /// `nil`: only to read.
    let decision: (any DecisionProviding)?

    private var ticks: Set<Int> { decision == nil ? [] : request.tickable }
    private var takesParts: Bool { decision != nil && request.partial != nil }

    /// What the answer on screen does with one that is not simply allowed.
    private func fate(of index: Int) -> String? {
        guard takesParts, let decision else { return nil }
        if decision.answer.refused.contains(index) { return "Will be refused." }
        return ticks.contains(index) ? nil : "Always included."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Metrics.gap) {
            Text(
                takesParts
                    ? "Tick what you allow this agent to do. The rest is refused:"
                    : ticks.isEmpty ? "Approving allows this agent to:" : "Tick each thing you allow this agent to do:"
            )
                .font(.subheadline).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(Array(content.capabilities.enumerated()), id: \.offset) { index, capability in
                if let decision, ticks.contains(index) {
                    let isTicked = decision.confirmed.contains(index)
                    Button {
                        decision.confirm(index, !isTicked, of: request)
                    } label: {
                        CapabilityRow(
                            capability: capability, tick: isTicked, isInTickedList: true, fate: fate(of: index))
                    }
                    .buttonStyle(.plain)
                    .disabled(decision.phase != .open)
                    .accessibilityAddTraits(.isToggle)
                    .accessibilityValue(isTicked ? "ticked" : takesParts ? "not ticked, will be refused" : "not ticked")
                    .sensoryFeedback(.selection, trigger: isTicked)
                } else {
                    CapabilityRow(
                        capability: capability, isInTickedList: !ticks.isEmpty, fate: fate(of: index))
                }
            }
            if decision?.answer.worksAsApp == true {
                Label(
                    "Its pushes and pull requests will appear under the name of the box's App, not yours.",
                    systemImage: "person.crop.circle.badge.questionmark"
                )
                .font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// cylinder's risk lines, as it wrote them. Nothing to tick.
struct RisksSection: View {
    let content: RequestContent

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Why cylinder asks you:")
                .font(.subheadline).foregroundStyle(.secondary)
                .accessibilityAddTraits(.isHeader)
            ForEach(content.risks) { risk in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: Self.symbol(risk.level))
                        .foregroundStyle(Self.tone(risk.level))
                        .frame(minWidth: Metrics.icon)
                        .accessibilityLabel(Self.name(risk.level))
                    Text(verbatim: risk.text).font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // A level this app does not know is shown like the worst.
    static func symbol(_ level: RiskLevel) -> String {
        switch level {
        case .info: "info.circle"
        case .warn: "exclamationmark.circle"
        default: "exclamationmark.triangle.fill"
        }
    }

    private static func tone(_ level: RiskLevel) -> AnyShapeStyle {
        switch level {
        case .info: AnyShapeStyle(.secondary)
        case .warn: AnyShapeStyle(Tone.caution)
        default: AnyShapeStyle(Tone.danger)
        }
    }

    private static func name(_ level: RiskLevel) -> String {
        switch level {
        case .info: "Note"
        case .warn: "Warning"
        default: "Danger"
        }
    }
}

/// How long the access lasts, and what the owner may choose about it.
struct TermsSection: View {
    let request: RequestModel
    let grant: GrantSubject
    @Binding var lifetime: Duration?
    let isEditable: Bool
    /// What is picked for a job's request. `nil` when nothing is, or when nobody here knows it.
    var scope: GrantScope?
    var pick: (GrantScope) -> Void = { _ in }

    /// One run has its own end.
    var shorterTimes: [Duration] { isEditable ? request.lifetimes(for: scope) : [] }
    var time: String {
        guard let offer = request.scopes else { return Wording.lifetime(grant, shortenedTo: lifetime) }
        return Wording.lifetime(offer, scope, shortenedTo: lifetime)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let offer = request.scopes, let content = request.verifiedContent {
                ScopeSection(
                    request: request, offer: offer, content: content, scope: scope, pick: isEditable ? pick : nil)
            }
            TermRow(symbol: "clock") {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: time).font(.callout)
                    Text(verbatim: "\(grant.mode) mode" + (lifetime == nil ? "" : " · shortened by you"))
                        .font(.footnote).foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityElement(children: .combine)
            } control: {
                if !shorterTimes.isEmpty {
                    Menu {
                        Picker("Give it for", selection: $lifetime) {
                            Text("The full time").tag(Duration?.none)
                            ForEach(shorterTimes, id: \.self) { time in
                                Text(verbatim: "At most \(Wording.span(time))").tag(Duration?.some(time))
                            }
                        }
                        .pickerStyle(.inline)
                    } label: {
                        Text(lifetime == nil ? "Shorten" : "Change").font(.subheadline.weight(.medium)).foregroundStyle(.tint)
                    }
                    .menuStyle(.button).buttonStyle(.borderless).fixedSize()
                    .accessibilityLabel("Shorten the time")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// One line about the terms of an approval: a symbol, what holds now, and a control to change it.
struct TermRow<Value: View, Control: View>: View {
    let symbol: String
    @ViewBuilder var value: Value
    @ViewBuilder var control: Control

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: symbol).foregroundStyle(.secondary).frame(minWidth: Metrics.icon)
                .accessibilityHidden(true)
            FlexRow(spacing: 10) {
                value
                Spacer(minLength: 0)
                control
            }
        }
    }
}

/// One line the agent will read.
struct NoteField: View {
    @Binding var note: String
    var isBordered = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            if !isBordered {
                Image(systemName: "arrowshape.turn.up.left").foregroundStyle(.secondary)
                    .frame(minWidth: Metrics.icon).accessibilityHidden(true)
            }
            field
            if note.unicodeScalars.count > 150 {
                Text(verbatim: "\(note.unicodeScalars.count)/200").font(.caption).monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        }
        .onChange(of: note) { note = NoteText.clean(note) }
    }

    @ViewBuilder private var field: some View {
        let field = TextField("Add a note for the agent", text: $note)
            .submitLabel(.done)
            .accessibilityHint("Optional. The agent reads it, with an approval or a denial.")
        if isBordered {
            field.textFieldStyle(.roundedBorder).controlSize(.large)
        } else {
            field.textFieldStyle(.plain).font(.callout)
        }
    }
}
#endif

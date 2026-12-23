// Small pieces that several screens use.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

struct Chip: View {
    enum Look { case strong, word, caution, plain, filledDanger }
    let text: String
    var look: Look = .plain

    init(_ text: String, _ look: Look = .plain) {
        self.text = text
        self.look = look
    }

    /// How a capability, a grant or a request is approved.
    init(tier: Tier, filled: Bool = false) {
        self.init(Wording.tier(tier), tier == .strong || tier == .deny ? (filled ? .filledDanger : .strong) : tier == .word ? .word : .plain)
    }

    var body: some View {
        Text(verbatim: text)
            .font(.caption.weight(.semibold))
            .padding(.horizontal, 7).padding(.vertical, 2)
            .foregroundStyle(foreground)
            .background(background, in: RoundedRectangle(cornerRadius: 10))
            .fixedSize(horizontal: false, vertical: true)
    }

    private var foreground: AnyShapeStyle {
        switch look {
        case .strong: AnyShapeStyle(Tone.danger)
        case .word: AnyShapeStyle(Tone.word)
        case .caution: AnyShapeStyle(Tone.caution)
        case .plain: AnyShapeStyle(.secondary)
        case .filledDanger: AnyShapeStyle(.white)
        }
    }

    private var background: AnyShapeStyle {
        switch look {
        case .strong: AnyShapeStyle(Tone.dangerTint)
        case .word: AnyShapeStyle(Tone.wordTint)
        case .caution: AnyShapeStyle(Tone.cautionTint)
        case .plain: AnyShapeStyle(.fill.tertiary)
        case .filledDanger: AnyShapeStyle(Tone.dangerFill)
        }
    }
}

/// The title of a section of a list.
struct SectionHead: View {
    let title: String
    var trailing: String?

    init(_ title: String, trailing: String? = nil) {
        self.title = title
        self.trailing = trailing
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                .accessibilityAddTraits(.isHeader)
            Spacer()
            if let trailing { Text(trailing).font(.subheadline).foregroundStyle(.secondary) }
        }
        .padding(.horizontal, Metrics.pad)
    }
}

struct Chevron: View {
    var body: some View {
        Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary)
            .accessibilityHidden(true)
    }
}

/// cylinder's mark in front of its own line.
struct CylinderMark: View {
    var body: some View {
        Image(systemName: "cylinder.split.1x2.fill").accessibilityLabel("cylinder")
    }
}

/// How long a request still runs. Red near the end, and always in words.
struct TimeLeft: View {
    let end: Date
    var withSymbol = true
    var onDanger = false
    var urgentBelow = Wording.urgentBelow

    var body: some View {
        Live(every: 1) { now in
            let isUrgent = end.timeIntervalSince(now) < urgentBelow
            HStack(spacing: 5) {
                if withSymbol { Image(systemName: "timer").accessibilityHidden(true) }
                Text(Wording.timeLeft(until: end, now: now)).monospacedDigit()
            }
            .font(.subheadline.weight(isUrgent || onDanger ? .semibold : .regular))
            .foregroundStyle(
                onDanger ? AnyShapeStyle(.white) : isUrgent ? AnyShapeStyle(Tone.danger) : AnyShapeStyle(.secondary))
            .keepsItsWidth()
        }
    }
}

/// Something to know, above a list or an open request. Opaque, never glass.
struct Banner<Actions: View>: View {
    let message: Message
    @ViewBuilder var actions: Actions

    init(_ message: Message, @ViewBuilder actions: () -> Actions) {
        self.message = message
        self.actions = actions()
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: message.symbol).foregroundStyle(message.look.tone).frame(width: Metrics.icon)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(message.title).font(.headline)
                ForEach(message.lines, id: \.self) { line in
                    Text(line).font(.subheadline)
                }
                if let command = message.command { CommandText(command) }
                FlexRow(spacing: 16) { actions }
                    .font(.subheadline.weight(.semibold))
                    .textButtons()
                    .padding(.top, 2)
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Metrics.pad).padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background { Rectangle().fill(message.look.tint) }
        .accessibilityElement(children: .contain)
    }
}

extension Banner where Actions == EmptyView {
    init(_ message: Message) { self.init(message) { EmptyView() } }
}

extension Message.Look {
    var tone: AnyShapeStyle {
        switch self {
        case .good: AnyShapeStyle(Tone.good)
        case .neutral: AnyShapeStyle(.secondary)
        case .caution: AnyShapeStyle(Tone.caution)
        case .danger: AnyShapeStyle(Tone.danger)
        }
    }

    fileprivate var tint: AnyShapeStyle {
        switch self {
        case .good, .neutral: AnyShapeStyle(.fill.quaternary)
        case .caution: AnyShapeStyle(Tone.cautionTint)
        case .danger: AnyShapeStyle(Tone.dangerTint)
        }
    }
}

/// A command for a terminal, to select and copy.
struct CommandText: View {
    let command: String
    init(_ command: String) { self.command = command }
    var body: some View {
        Text(verbatim: command)
            .font(.callout.monospaced()).unhyphenated()
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(.fill.tertiary, in: RoundedRectangle(cornerRadius: 8))
    }
}

/// Under every list that nobody signed.
struct ReportNote: View {
    static let text = "This list is a report from your hub. The boxes did not sign it."
    var body: some View {
        Label(Self.text, systemImage: "info.circle")
            .font(.footnote).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, Metrics.pad).padding(.vertical, 14)
    }
}

/// A name and its value, as on a detail page. Below each other when the text is large.
struct FactRow: View {
    let name: String
    let value: String
    var monospaced = false
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ name: String, _ value: String, monospaced: Bool = false) {
        self.name = name
        self.value = value
        self.monospaced = monospaced
    }

    var body: some View {
        FlexRow(spacing: 12) {
            Text(name).foregroundStyle(.secondary)
            Spacer(minLength: 0)
            Text(verbatim: value)
                .font(monospaced ? .callout.monospaced() : .body).unhyphenated()
                .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                .textSelection(.enabled)
                // On the text itself too: seen once cut to one line in the app, not reproduced since.
                .fixedSize(horizontal: false, vertical: true)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Metrics.pad).padding(.vertical, 8)
        .accessibilityElement(children: .combine)
    }
}

/// How a list stands: a spinner before the first answer, else nothing. What is wrong with the
/// connection is said once, by `ConnectionBanner`.
struct ListStatus: View {
    let state: ListState
    let isEmpty: Bool
    var body: some View {
        if isEmpty, state == .loading {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity).padding(.vertical, 24)
                .accessibilityLabel("Loading")
        }
    }
}

extension ListState {
    var isStale: Bool { if case .stale = self { true } else { false } }
    var asOf: Date? {
        switch self {
        case .loading: nil
        case .loaded(let asOf): asOf
        case .stale(let asOf, _): asOf
        }
    }
}

extension View {
    /// The last known content while the hub does not answer.
    func dimmed(_ isStale: Bool) -> some View { opacity(isStale ? 0.55 : 1) }

    /// The background of the content layer. Never glass.
    func plainContent() -> some View {
        #if os(iOS)
        background(Ink.page)
        #else
        self
        #endif
    }
}

/// Runs its action once and is off until it is over.
struct AsyncButton<Label: View>: View {
    var role: ButtonRole?
    let action: @MainActor () async -> Void
    @ViewBuilder let label: Label
    @State private var isRunning = false

    init(role: ButtonRole? = nil, action: @escaping @MainActor () async -> Void, @ViewBuilder label: () -> Label) {
        self.role = role
        self.action = action
        self.label = label()
    }

    var body: some View {
        Button(role: role) {
            guard !isRunning else { return }
            isRunning = true
            Task {
                await action()
                isRunning = false
            }
        } label: {
            label
        }
        .disabled(isRunning)
    }
}

extension AsyncButton where Label == Text {
    init(_ title: String, role: ButtonRole? = nil, action: @escaping @MainActor () async -> Void) {
        self.init(role: role, action: action) { Text(title) }
    }
}

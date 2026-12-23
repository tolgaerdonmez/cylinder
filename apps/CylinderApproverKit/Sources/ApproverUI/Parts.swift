// Small pieces that several screens use.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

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
enum ReportNote {
    static let text = "This list is a report from your hub. The boxes did not sign it."
}

extension ListState {
    var asOf: Date? {
        switch self {
        case .loading: nil
        case .loaded(let asOf): asOf
        case .stale(let asOf, _): asOf
        }
    }
}

extension View {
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

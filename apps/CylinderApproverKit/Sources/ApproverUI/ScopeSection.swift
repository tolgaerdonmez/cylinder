// What an approval is for: one run, or as long as the job. Contract 1.9 (proposed) brings the fields;
// until then no request has a choice and nothing shows this.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// What the owner may pick for a request of a job that asks for more than it has. Only for a request
/// whose signed bytes offer scopes.
struct ScopeChoice: Hashable, Sendable {
    enum Scope: Hashable, Sendable { case once, job }

    /// The scopes the request offers and this app knows, the narrow one first.
    let offered: [Scope]
    /// The program and its arguments, from the agent. `nil`: the agent names none.
    let command: [AgentText]?
    let onceAtMost: Duration
    /// The name of the job, from the agent.
    let job: AgentText?
    /// What is left of the job's own access.
    let jobAtMost: Duration
    /// As `RequestModel.boxIsEnforced`.
    let boxIsEnforced: Bool?

    /// `nil` when nothing is offered: then there is no choice and no scope in the decision.
    init?(
        offered: Set<Scope>, command: [AgentText]?, onceAtMost: Duration, job: AgentText?, jobAtMost: Duration,
        boxIsEnforced: Bool?
    ) {
        guard !offered.isEmpty else { return nil }
        self.offered = [.once, .job].filter(offered.contains)
        self.command = command.flatMap { $0.isEmpty ? nil : $0 }
        self.onceAtMost = onceAtMost
        self.job = job
        self.jobAtMost = jobAtMost
        self.boxIsEnforced = boxIsEnforced
    }

    /// Picked before the owner touches anything: one run, wherever it is offered.
    var preselected: Scope { offered[0] }

    /// The command as one line. An argument with a space or a sign in it is quoted as in a shell, so
    /// that two arguments never look like one.
    var commandLine: String? {
        command?.map { argument in
            let text = argument.description
            let isPlain = !text.isEmpty && text.unicodeScalars.allSatisfy(Self.plain.contains)
            return isPlain ? text : "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
        }
        .joined(separator: " ")
    }
    private static let plain = CharacterSet(
        charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_=+./:,@%")

    static func title(_ scope: Scope) -> String {
        switch scope {
        case .once: "Only this run"
        case .job: "Until the job ends"
        }
    }

    /// What cylinder does not do, in the place where one could think that it does.
    var unchecked: String {
        boxIsEnforced == true
            ? "cylinder limits this to one run. It does not check which command runs."
            : "cylinder does not check which command runs."
    }
}

/// The pick, and what it means.
struct ScopeSection: View {
    let choice: ScopeChoice
    @Binding var scope: ScopeChoice.Scope
    let isEditable: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if isEditable, choice.offered.count > 1 {
                picker
            } else {
                Text(ScopeChoice.title(scope)).font(.callout.weight(.medium))
            }
            switch scope {
            case .once: once
            case .job: job
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var picker: some View {
        // The system's pickers cut the words when they are very large.
        if typeSize.isAccessibilitySize {
            ForEach(choice.offered, id: \.self) { offered in
                Button {
                    scope = offered
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Image(systemName: offered == scope ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(offered == scope ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                            .accessibilityHidden(true)
                        Text(ScopeChoice.title(offered)).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(offered == scope ? .isSelected : [])
            }
        } else {
            Picker("Allow this for", selection: $scope) {
                ForEach(choice.offered, id: \.self) { Text(ScopeChoice.title($0)).tag($0) }
            }
            .pickerStyle(.segmented).labelsHidden()
        }
    }

    @ViewBuilder private var once: some View {
        if let line = choice.commandLine {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: "\u{2066}“\(line)”\u{2069}")
                    .font(.callout.monospaced()).unhyphenated()
                    .fixedSize(horizontal: false, vertical: true)
                Text("Command, written by the agent").font(.footnote).foregroundStyle(.secondary)
            }
            .padding(.leading, 14)
            .overlay(alignment: .leading) { Capsule().fill(.tertiary).frame(width: 3) }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("The agent writes this command: “\(line)”.")
        } else {
            Text("One run of a command the agent picks.").font(.callout)
                .fixedSize(horizontal: false, vertical: true)
        }
        Label(choice.unchecked, systemImage: "info.circle")
            .font(.footnote).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var job: some View {
        Text("The agent keeps this until its job \(name)ends.").font(.callout)
            .fixedSize(horizontal: false, vertical: true)
    }
    private var name: Text {
        guard let job = choice.job, !job.description.isEmpty else { return Text(verbatim: "") }
        return Text("\(Text.agent(job)) ")
    }
}

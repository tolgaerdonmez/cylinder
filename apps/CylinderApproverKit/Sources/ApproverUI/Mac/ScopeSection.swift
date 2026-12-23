#if os(macOS)
// What an approval is for when a running job asks for more: one run, or as long as the job.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The pick, and what it means.
struct ScopeSection: View {
    let request: RequestModel
    let offer: ScopeOffer
    let content: RequestContent
    /// `nil`: nothing is picked, or nobody here knows what was.
    let scope: GrantScope?
    /// `nil`: only to read.
    let pick: ((GrantScope) -> Void)?
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let pick {
                picker(pick)
                if !offer.isSent {
                    Text("Your hub is older and can only pass on one run.").font(.footnote).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else if let scope {
                Text(Wording.scope(scope)).font(.callout.weight(.medium))
            }
            if scope == .job {
                Text("The agent keeps this until its job \(name)ends.").font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let command = content.command {
                AgentCommandView(command: command)
            } else {
                Text(scope == .once ? "One run of a command the agent picks." : "The agent picks what it runs.")
                    .font(.callout).fixedSize(horizontal: false, vertical: true)
            }
            Label(
                Wording.unchecked(scope, isEnforced: request.boxIsEnforced), systemImage: "info.circle"
            )
            .font(.footnote).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var name: Text {
        guard let job = content.requester.claimedJob, !job.description.isEmpty else { return Text(verbatim: "") }
        return Text("\(Text.agent(job)) ")
    }

    @ViewBuilder private func picker(_ pick: @escaping (GrantScope) -> Void) -> some View {
        if offer.choices == [.once] {
            Text(Wording.scope(.once)).font(.callout.weight(.medium))
        } else if typeSize.isAccessibilitySize || offer.choices.count == 1 {
            // The system's pickers cut the words when they are very large, and with a single choice
            // they would look as if it were taken.
            rows(pick)
        } else {
            // In a narrow window the segments would push the page out of it.
            ViewThatFits(in: .horizontal) {
                Picker("Allow this for", selection: Binding { scope } set: { if let new = $0 { pick(new) } }) {
                    ForEach(offer.choices, id: \.self) { Text(Wording.scope($0)).tag(GrantScope?.some($0)) }
                }
                .pickerStyle(.segmented).labelsHidden()
                rows(pick)
            }
        }
    }

    private func rows(_ pick: @escaping (GrantScope) -> Void) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if scope == nil {
                Text("Pick this to approve:").font(.subheadline).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(offer.choices, id: \.self) { choice in row(choice, pick) }
        }
    }

    private func row(_ choice: GrantScope, _ pick: @escaping (GrantScope) -> Void) -> some View {
        let isPicked = choice == scope
        return Button {
            pick(choice)
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: isPicked ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(isPicked ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                    .accessibilityHidden(true)
                Text(Wording.scope(choice)).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isPicked ? .isSelected : [])
    }
}

/// A command an agent named: whole, monospaced, in quotation marks, with a bar like its other words.
struct AgentCommandView: View {
    let command: AgentCommand

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: "\u{2066}“\(command.text)”\u{2069}")
                .font(.callout.monospaced()).unhyphenated()
                .fixedSize(horizontal: false, vertical: true)
            Text("Command, written by the agent").font(.footnote).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.leading, 14)
        .overlay(alignment: .leading) { Capsule().fill(.tertiary).frame(width: 3) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("The agent writes this command: “\(command.text)”.")
    }
}

/// Why an orchestrator decided: the words of an agent, not of the owner.
struct OrchestratorReason: View {
    let reason: AgentText
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text.agent(reason)
            Text("The orchestrator's reason. It is an agent too.").font(.footnote).foregroundStyle(.secondary)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}
#endif

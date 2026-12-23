#if os(macOS)
// The agent's voice. What an agent wrote is in the serif face and in quotation marks, everywhere;
// everything in the system face comes from cylinder or from this app.
import ApprovalProtocol
import ApproverCore
import SwiftUI

extension Text {
    /// The agent's words inside a line of ours: quoted, serif, and kept apart, so that words written
    /// from right to left do not reorder the line.
    static func agent(_ text: AgentText) -> Text {
        Text(verbatim: "\u{2068}“\(text)”\u{2069}").fontDesign(.serif)
    }
}

/// Shows text an agent wrote: verbatim, with no link or markup, all of it, serif and in quotation
/// marks. The caller adds the label that says whose words these are.
public struct AgentTextView: View {
    private let text: AgentText
    public init(_ text: AgentText) { self.text = text }

    public var body: some View {
        Text.agent(text)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The name of a job, which the agent chose itself. In our own words when there is none.
struct AgentName: View {
    let name: AgentText?
    var body: some View {
        if let name, !name.description.isEmpty {
            Text.agent(name)
        } else {
            Text("Unnamed agent").foregroundStyle(.secondary)
        }
    }
}

extension AgentText {
    /// For VoiceOver, inside a sentence of ours.
    var spoken: String { "“\(self)”" }
}

/// The agent's explanation as a letter: a bar at its side, and below it who wrote it.
struct AgentLetter: View {
    let explanation: AgentExplanation
    var signature = "Written by the agent. cylinder has not checked it."

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            AgentTextView(explanation.what)
                .font(.title3.weight(.semibold))
            AgentTextView(explanation.why)
                .font(.body)
                .lineSpacing(2)
            Text(signature)
                .font(.footnote).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.leading, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .leading) { Capsule().fill(.tertiary).frame(width: 3) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            "The agent writes: \(explanation.what.spoken). Its reason: \(explanation.why.spoken). \(signature)")
    }
}
#endif

import ApprovalProtocol
import ApproverCore
import SwiftUI

/// A waiting request, like a mail: who, the agent's sentence, two lines of its reason, one line from
/// cylinder. It opens the request and offers nothing else.
struct RequestRow: View {
    let request: RequestModel
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            if let content = request.verifiedContent {
                verified(content)
            } else {
                notVerified
            }
        }
        .buttonStyle(.row)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction(.default, open)
    }

    private func verified(_ content: RequestContent) -> some View {
        frame(isDangerous: request.isDangerous) {
            if request.isDangerous {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Tone.danger)
            } else {
                Circle().fill(.tint).frame(width: 10, height: 10).padding(.top, 5)
            }
        } text: {
            FlexRow {
                AgentName(name: content.requester.claimedJob).font(.headline).shortName()
                Text(verbatim: request.box).font(.subheadline).foregroundStyle(.secondary).shortName()
                    .layoutPriority(1)
                Spacer(minLength: 4)
                HStack(spacing: 6) {
                    TimeLeft(end: content.expiresAt, withSymbol: false)
                    Chevron()
                }
                .layoutPriority(2)
            }
            Text.agent(content.explanation.what)
                .font(.body.weight(.medium)).lineLimit(3)
            Text.agent(content.explanation.why)
                .font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            FactLine(request: request, content: content, font: .footnote, isOverview: true).padding(.top, 2)
            if request.scopes != nil {
                Text("A running job asks for more").font(.footnote).foregroundStyle(.secondary)
            }
            if !request.isSupported {
                Text("Update the app to decide this").font(.footnote.weight(.medium)).foregroundStyle(Tone.caution)
            } else if case .elsewhere(let devices) = request.decidability {
                Text(verbatim: devices.isEmpty ? "Decide it at a terminal" : "Decide it on \(Wording.list(devices, "or"))")
                    .font(.footnote.weight(.medium)).foregroundStyle(.secondary)
            }
        }
    }

    /// Nothing the request says about itself is repeated here.
    private var notVerified: some View {
        frame(isDangerous: false) {
            Image(systemName: "xmark.shield.fill").foregroundStyle(Tone.danger)
        } text: {
            HStack(alignment: .firstTextBaseline) {
                Text("Not verified").font(.headline)
                Spacer(minLength: 4)
                Chevron()
            }
            Text(verbatim: Wording.failure(request.failure) + " You can only deny it.")
                .font(.subheadline).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func frame(
        isDangerous: Bool, @ViewBuilder symbol: () -> some View, @ViewBuilder text: () -> some View
    ) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Group { symbol() }.frame(minWidth: 22)
            VStack(alignment: .leading, spacing: 5) { text() }
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 12).padding(.horizontal, Metrics.pad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background { if isDangerous { Rectangle().fill(Tone.dangerTint) } }
        .overlay(alignment: .leading) { if isDangerous { Rectangle().fill(Tone.dangerFill).frame(width: 4) } }
    }

    private var spoken: String {
        guard let content = request.verifiedContent else {
            return "Request that is not verified. \(Wording.failure(request.failure)) You can only deny it."
        }
        let name = content.requester.claimedJob.map { "An agent that calls itself \($0.spoken)" } ?? "An agent without a name"
        return "\(request.isDangerous ? "Strong request" : "Request"). \(name), on \(request.box), "
            + "writes: \(content.explanation.what.spoken). \(content.explanation.why.spoken). "
            + "cylinder says: \(Wording.tier(content.tier)), \(Wording.facts(content))."
            + (request.scopes == nil ? "" : " A running job asks for more.")
    }
}

/// A request that is over.
struct EarlierRow: View {
    let request: EarlierRequestModel

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).font(.footnote.weight(.bold))
                .foregroundStyle(request.resolution.state == .approved ? AnyShapeStyle(Tone.good) : AnyShapeStyle(.secondary))
                .frame(minWidth: 22).padding(.top, 3).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                FlexRow {
                    if let content = request.content {
                        AgentName(name: content.requester.claimedJob).font(.body.weight(.medium)).shortName()
                    } else {
                        Text(verbatim: request.title).font(.body.weight(.medium))
                    }
                    Spacer(minLength: 4)
                    Live(every: 60) { now in
                        Text(verbatim: Wording.moment(request.resolution.at, now: now))
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                    .keepsItsWidth()
                }
                if let content = request.content {
                    Text.agent(content.explanation.what).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                }
                Text(verbatim: Wording.earlier(request.resolution))
                    .font(.footnote).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if let reason = request.resolution.orchestratorReason {
                    Text.agent(reason).font(.footnote).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.vertical, 10).padding(.horizontal, Metrics.pad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private var symbol: String {
        switch request.resolution.state {
        case .approved: "checkmark"
        case .denied: "xmark"
        default: "clock"
        }
    }
}

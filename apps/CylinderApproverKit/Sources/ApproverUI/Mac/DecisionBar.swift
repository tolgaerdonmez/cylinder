#if os(macOS)
// Deny and approve. The system's glass buttons, because these are controls. On a dangerous request deny
// is the main action and stands where approve is otherwise.
import ApproverCore
import SwiftUI

struct ActionBar: View {
    let actions: RequestPlan.Actions
    /// What is on screen. An action names exactly this.
    let request: RequestModel?
    let decision: any DecisionProviding
    let options: ApprovalOptions
    let close: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        GlassEffectContainer(spacing: 12) {
            // At accessibility sizes the actions stack, so that no label is cut.
            let layout =
                typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 12))
            layout {
                switch actions {
                case .dangerous:
                    approve(isDangerous: true).buttonStyle(.glass)
                    deny.buttonStyle(.glassProminent)
                case .normal:
                    deny.buttonStyle(.glass)
                    approve(isDangerous: false).buttonStyle(.glassProminent)
                case .denyOnly:
                    deny.buttonStyle(.glassProminent)
                case .sendAgain:
                    button("Close") { close() }.buttonStyle(.glass)
                    AsyncButton(action: { await decision.sendAgain() }) { label("Send again") }
                        .buttonStyle(.glassProminent)
                case .close:
                    button("Done") { close() }.buttonStyle(.glass)
                case .none: EmptyView()
                }
            }
            .controlSize(.large)
        }
    }

    private var isWorking: Bool { if case .working = decision.phase { true } else { false } }

    private func label(_ text: String) -> some View {
        Text(text).fontWeight(.semibold).frame(maxWidth: .infinity)
    }

    private func button(_ text: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) { label(text) }
    }

    private var deny: some View {
        AsyncButton {
            guard let request else { return }
            await decision.deny(request, note: options.note)
        } label: {
            label(decision.phase == .working(.deny) ? "Denying…" : "Deny")
        }
        .disabled(isWorking || request?.canDeny != true || decision.readiness == .notConnected)
    }

    private func approve(isDangerous: Bool) -> some View {
        let readiness = decision.readiness
        let danger = Wording.dangerName(request?.content?.tier).lowercased()
        return AsyncButton {
            guard let request else { return }
            await decision.approve(request, options)
        } label: {
            let text = Group {
                if decision.phase == .working(.approve) {
                    Text("Approving…")
                } else if case .unconfirmed(let missing) = readiness {
                    Text(verbatim: "Tick \(missing.count) to approve")
                } else if readiness == .nothingAllowed {
                    Text("Tick what you allow")
                } else if !decision.answer.refused.isEmpty, readiness == .ready {
                    Label(
                        "Approve \(decision.answer.ticked) of \(decision.answer.tickable)",
                        systemImage: PresenceSymbol.name)
                } else if readiness == .noScopePicked {
                    Text("Pick how long")
                } else {
                    Label(isDangerous ? "Approve \(danger)" : "Approve", systemImage: PresenceSymbol.name)
                }
            }
            .fontWeight(.semibold)
            .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
            .frame(maxWidth: .infinity)
            if isDangerous, readiness == .ready { text.foregroundStyle(Tone.danger) } else { text }
        }
        .disabled(readiness != .ready)
        .accessibilityHint(isDangerous ? "A \(danger) approval" : "")
    }
}
#endif

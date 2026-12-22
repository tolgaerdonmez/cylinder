// Deny and approve. The system's glass buttons, because these are controls. On a dangerous request deny
// is the main action and stands where approve is otherwise.
import ApproverCore
import LocalAuthentication
import SwiftUI

/// The symbol of what this device asks for before it signs.
enum PresenceSymbol {
    static let name: String = {
        #if os(macOS)
        "touchid"
        #else
        let context = LAContext()
        // Shows nothing. The type is known only after this call, also when it says no.
        _ = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        return switch context.biometryType {
        case .touchID: "touchid"
        case .none: "lock.open"
        default: "faceid"
        }
        #endif
    }()
}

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

    #if os(macOS)
    private static let smallestScale: CGFloat = 1
    #else
    private static let smallestScale: CGFloat = 0.75
    #endif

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
            .lineLimit(typeSize.isAccessibilitySize ? 2 : 1).minimumScaleFactor(Self.smallestScale)
            .frame(maxWidth: .infinity)
            if isDangerous, readiness == .ready { text.foregroundStyle(Tone.danger) } else { text }
        }
        .disabled(readiness != .ready)
        .accessibilityHint(isDangerous ? "A \(danger) approval" : "")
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

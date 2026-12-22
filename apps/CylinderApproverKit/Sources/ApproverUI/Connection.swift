import ApproverCore
import HubClient
import SwiftUI

/// One line under the title: which boxes are there.
struct ConnectionLine: View {
    let session: any SessionProviding
    var isShort = false

    var body: some View {
        Live { now in
            let (text, tone) = state(now)
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Circle().fill(tone).frame(width: 8, height: 8).accessibilityHidden(true)
                Text(verbatim: text).font(.footnote).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .combine)
        }
    }

    private func state(_ now: Date) -> (String, AnyShapeStyle) {
        switch session.connection {
        case .connecting: return ("Connecting…", AnyShapeStyle(.secondary))
        case .live:
            let boxes = Wording.boxes(session.roster.boxes, now: now, isShort: isShort)
            return (boxes.text, boxes.isGood ? AnyShapeStyle(Tone.good) : AnyShapeStyle(Tone.caution))
        case .unavailable: return ("Not connected", AnyShapeStyle(Tone.caution))
        }
    }
}

/// Why the hub cannot be used, what to do, and how old the content below is. Nothing while it can.
struct ConnectionBanner: View {
    let session: any SessionProviding
    /// When the list below was loaded.
    let asOf: Date?
    @State private var asksToForget = false

    var body: some View {
        if case .unavailable(let problem, _) = session.connection {
            Live { now in
                Banner(message(problem, now)) {
                    if session.connection.saysDeviceWasRemoved {
                        Button("Forget the pairing", role: .destructive) { asksToForget = true }
                        AsyncButton("Look again") { await session.reconnect() }
                    } else if problem != .appTooOld {
                        AsyncButton("Try again") { await session.reconnect() }
                    }
                }
            }
            .confirmationDialog(
                "Forget this pairing?", isPresented: $asksToForget, titleVisibility: .visible
            ) {
                Button("Forget it", role: .destructive) { Task { await session.forgetPairing() } }
            } message: {
                Text("The keys on this device are deleted. To use it again you pair it again.")
            }
        }
    }

    private func message(_ problem: HubProblem, _ now: Date) -> Message {
        var message = Wording.problem(problem, now: now)
        if message.command == nil { message.lines.append(Wording.age(asOf, now: now)) }
        return message
    }
}

/// Things to look at that are not requests: approver devices that came or went, a lost key, a Mac that
/// phones cannot reach.
struct AttentionBanners: View {
    let session: any SessionProviding

    var body: some View {
        ForEach(session.roster.notices) { notice in
            Banner(Wording.deviceNotice(notice)) {
                Button("OK") { session.roster.dismiss(notice) }
            }
            Divider()
        }
        if session.mustPairAgainToApprove {
            Banner(
                Message(
                    look: .caution, symbol: "person.badge.key", title: "Pair again to approve",
                    lines: [
                        "The faces or fingers on this device changed, so its key is gone. You can still read and deny.",
                        "Unpair this device under Boxes, then pair it again.",
                    ]))
            Divider()
        }
        if case .unreachable(let problem) = session.phoneAccess {
            Live { now in
                Banner(
                    Message(
                        look: .caution, symbol: "iphone.slash", title: "Your phone cannot reach this Mac",
                        lines: ["The hub runs, but not through Tailscale. \(Wording.problem(problem, now: now).title)."]))
            }
            Divider()
        }
    }
}

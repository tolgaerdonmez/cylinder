// What has to be known before a request is answered: no connection, a device that came or went, a lost key.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// One at a time, the most important first.
struct SessionNotes: View {
    let session: any SessionProviding
    @State private var asksToForget = false

    /// Whether there is one.
    static func hasOne(_ session: any SessionProviding) -> Bool {
        if case .unavailable = session.connection { return true }
        return !session.roster.notices.isEmpty || session.mustPairAgainToApprove || cutOff(session) != nil
    }

    /// Why phones cannot reach this Mac. Only a Mac knows.
    private static func cutOff(_ session: any SessionProviding) -> HubProblem? {
        if case .unreachable(let problem) = session.phoneAccess { problem } else { nil }
    }

    var body: some View {
        if case .unavailable(let problem, _) = session.connection {
            Live { now in
                CareNote(message: connection(problem, now)) {
                    if session.connection.saysDeviceWasRemoved {
                        Button("Forget the pairing") { asksToForget = true }.foregroundStyle(Ink.no)
                        AsyncButton("Look again") { await session.reconnect() }
                    } else if problem != .appTooOld {
                        AsyncButton("Try again") { await session.reconnect() }
                    }
                }
            }
            .confirmationDialog("Forget this pairing?", isPresented: $asksToForget, titleVisibility: .visible) {
                Button("Forget it", role: .destructive) { Task { await session.forgetPairing() } }
            } message: {
                Text("The keys on this \(Words.device) are deleted. To use it again you pair it again.")
            }
        } else if let notice = session.roster.notices.first {
            CareNote(message: Wording.deviceNotice(notice)) { Button("OK") { session.roster.dismiss(notice) } }
        } else if session.mustPairAgainToApprove {
            CareNote(
                message: Message(
                    look: .caution, symbol: "person.badge.key", title: "Pair again to approve",
                    lines: [
                        "The faces or fingers on this \(Words.device) changed, so its key is gone. You can still read and deny.",
                        "Unpair it \(Words.settingsPlace). Then pair it again.",
                    ]))
        } else if let problem = Self.cutOff(session) {
            Live { now in CareNote(message: Wording.phoneCannotReach(problem, now: now)) }
        }
    }

    private func connection(_ problem: HubProblem, _ now: Date) -> Message {
        var message = Wording.problem(problem, now: now)
        if message.command == nil { message.lines.append(Wording.age(session.pending.state.asOf, now: now)) }
        return message
    }
}

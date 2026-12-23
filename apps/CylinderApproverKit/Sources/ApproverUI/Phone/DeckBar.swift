// What stands above the deck, and in its place when nothing waits.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// How many wait, and while one Face ID still counts, that it does. A tap ends that.
struct WaitingTitle: View {
    let deck: Deck
    private var presence: any PresenceProviding { deck.session.presence }

    var body: some View {
        if let until = presence.rememberedUntil {
            Live(every: 5) { now in
                let left = Words.remembered(until: until, now: now)
                Menu {
                    Section("Your last \(PresenceSymbol.word) counts for five minutes, or until the phone locks.") {
                        Button("Ask for \(PresenceSymbol.word) again", systemImage: PresenceSymbol.name) { presence.forget() }
                    }
                } label: {
                    VStack(spacing: 0) {
                        title
                        HStack(spacing: Space.xs) {
                            Image(systemName: "lock.open")
                            Text(verbatim: "No \(PresenceSymbol.word), \(left)").monospacedDigit()
                        }
                        .font(Letters.small).foregroundStyle(Ink.quiet)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(deck.count) waiting. No \(PresenceSymbol.word) is asked for \(left)")
            }
        } else {
            title.accessibilityAddTraits(.isHeader)
        }
    }

    private var title: some View {
        Text(verbatim: deck.count == 0 ? " " : "\(deck.count) waiting").font(Letters.strong).foregroundStyle(.primary)
            .accessibilityHidden(deck.count == 0)
    }
}

struct AccessButton: View {
    let session: any SessionProviding
    let act: () -> Void

    var body: some View {
        let count = session.grants.counts.word + session.grants.counts.strong
        Button(action: act) {
            HStack(spacing: Space.s) {
                Image(systemName: "key.fill")
                Text(verbatim: "\(count)").monospacedDigit()
            }
            .font(Letters.strong)
        }
        .accessibilityLabel("\(count == 0 ? "Nobody has" : count == 1 ? "1 has" : "\(count) have") access now")
    }
}

/// What has to be known before a request is answered. One at a time, the most important first.
struct DeckNotes: View {
    let session: any SessionProviding
    @State private var asksToForget = false

    var body: some View {
        if case .unavailable(let problem, _) = session.connection {
            Live { now in
                note(connection(problem, now)) {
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
                Text("The keys on this iPhone are deleted. To use it again you pair it again.")
            }
        } else if let notice = session.roster.notices.first {
            note(Wording.deviceNotice(notice)) { Button("OK") { session.roster.dismiss(notice) } }
        } else if session.mustPairAgainToApprove {
            note(
                Message(
                    look: .caution, symbol: "person.badge.key", title: "Pair again to approve",
                    lines: [
                        "The faces or fingers on this iPhone changed, so its key is gone. You can still read and deny.",
                        "Unpair it under the key, in Settings. Then pair it again.",
                    ])) { EmptyView() }
        }
    }

    /// Never so high that it takes the place of the deck.
    private func note(_ message: Message, @ViewBuilder _ actions: () -> some View) -> some View {
        FittedScroll(maxHeight: 260) { CareNote(message: message, actions: actions) }
    }

    private func connection(_ problem: HubProblem, _ now: Date) -> Message {
        var message = Wording.problem(problem, now: now)
        if message.command == nil { message.lines.append(Wording.age(session.pending.state.asOf, now: now)) }
        return message
    }
}

struct NothingWaits: View {
    let session: any SessionProviding

    private var title: String {
        switch session.connection {
        case .live: session.pending.state.asOf == nil ? "Looking…" : "Nothing is waiting"
        case .connecting: "Looking…"
        // Nobody knows what waits now.
        case .unavailable: session.pending.state.asOf == nil ? "Not known" : "Nothing was waiting"
        }
    }

    var body: some View {
        let count = session.grants.counts.word + session.grants.counts.strong
        ScrollView {
            VStack(spacing: Space.s) {
                Text(title).font(Letters.large)
                Group {
                    if session.grants.state.asOf != nil {
                        Text(verbatim: "\(count == 0 ? "No agent has" : count == 1 ? "1 agent has" : "\(count) agents have") access now.")
                    }
                    if let asked = session.pending.lastAskedAt {
                        Live(every: 60) { now in Text(verbatim: "Last asked \(Wording.atMoment(asked, now: now)).") }
                    }
                }
                .font(Letters.plain).foregroundStyle(Ink.quiet)
            }
            .multilineTextAlignment(.center)
            .padding(Space.l)
            .containerRelativeFrame([.horizontal, .vertical])
        }
        .scrollBounceBehavior(.basedOnSize)
        .refreshable { await session.pending.refresh() }
    }
}

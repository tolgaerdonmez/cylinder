// What stands on the deck for a few seconds after an answer.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// A no can be taken back or explained, a yes can be ended, and an answer that came to nothing leads to its
/// card.
struct OutcomeBar: View {
    let deck: Deck
    let outcome: Outcome
    @State private var writes = false
    @Environment(\.approverClock) private var clock

    private var card: Card { outcome.card }
    private var box: String { card.request?.box ?? "the box" }
    /// It lies in the deck again.
    private var isBack: Bool { deck.cards.contains { $0 === card } }

    private var text: String {
        if isBack { return backText }
        if outcome.stage == .undo { return NoteText.toSend(card.note) == nil ? "Denied" : "Denied, with a note" }
        if let grant = outcome.ended {
            if outcome.isUnlisted { return "Not ended. Look under the key." }
            let ending = deck.session.grants.grants.first { $0.id == grant }?.ending
            return ending.map { Wording.ending($0, box: box, now: clock.now()).title } ?? "Ending…"
        }
        guard outcome.verdict == .approve, card.isMine else {
            return Wording.outcome(card.phase, box: box, now: clock.now())?.title ?? "Denied"
        }
        if card.stand == .waitingForBox { return "Sent to \(box)" }
        let refused = card.drawn.map { $0.things($0.answer.refused).count } ?? 0
        return refused == 0 ? "Allowed" : "Allowed \(card.drawn?.answer.ticked ?? 0), refused \(refused)"
    }

    private var backText: String {
        switch card.phase {
        case .notDelivered(let verdict, _): "Your \(verdict == .approve ? "yes" : "no") did not arrive"
        case .refusedByBox: "\(box) refused your answer"
        default:
            card.decision?.notice == .changed
                ? "A request changed" : card.said != nil ? "Not denied" : "\(box) did not take your answer"
        }
    }

    private var isGood: Bool { outcome.verdict == .approve && !isBack && outcome.ended == nil }

    var body: some View {
        HStack(spacing: Space.m) {
            Image(systemName: isBack ? "arrow.uturn.backward" : isGood ? "checkmark" : "xmark")
                .foregroundStyle(isBack ? Ink.care : isGood ? Ink.yes : Ink.no).accessibilityHidden(true)
            Text(verbatim: text).lineLimit(1).minimumScaleFactor(0.7)
            Spacer(minLength: 0)
            if isBack {
                Button("Show") { deck.show(card.id) }
            } else if outcome.stage == .undo {
                Button("Say why") {
                    writes = true
                    deck.hold(outcome, true)
                }
                Button { deck.undo(outcome) } label: {
                    HStack(spacing: Space.s) {
                        Drain(from: outcome.from, until: outcome.until, isHeld: outcome.isHeld)
                        Text("Undo")
                    }
                }
            } else if isGood, case .decidedHere(let receipt) = card.phase, receipt.grant != nil {
                Button("End it") { deck.end(outcome) }.foregroundStyle(Ink.no)
            }
        }
        .buttonStyle(.plain).font(Letters.strong)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .padding(.horizontal, Space.l).frame(minHeight: Answers.height + 12)
        // The text of the card must not show through the text of the bar.
        .background(Ink.card.opacity(0.8), in: Capsule())
        .glassEffect(.regular.interactive(), in: .capsule)
        .transition(.move(edge: .bottom).combined(with: .opacity))
        .sheet(isPresented: $writes, onDismiss: { deck.hold(outcome, false) }) {
            NoteSheet(note: Bindable(card).note, title: "Why not?", send: "Send")
        }
        .accessibilityElement(children: .contain)
        .onChange(of: text, initial: true) { AccessibilityNotification.Announcement(text).post() }
    }
}

/// One line that goes with an answer. The agent reads it.
struct NoteSheet: View {
    @Binding var note: String
    let title: String
    let send: String
    @Environment(\.dismiss) private var dismiss
    @FocusState private var isWriting: Bool
    private let quick = ["Ask for less.", "Not now, ask again later.", "Do it without this access."]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.m) {
                HStack {
                    Text(title).font(Letters.title).accessibilityAddTraits(.isHeader)
                    Spacer()
                    Button(send) { dismiss() }.buttonStyle(.glassProminent).tint(Ink.yesButton)
                }
                TextField("The agent reads this", text: $note, axis: .vertical)
                    .font(Letters.plain).lineLimit(1...3).focused($isWriting)
                    .textFieldStyle(.plain).submitLabel(.done)
                    .padding(Space.m)
                    .background(Ink.speech, in: RoundedRectangle(cornerRadius: Corner.inner, style: .continuous))
                    // Return sends it: a note is one line.
                    .onChange(of: note) {
                        let ends = note.hasSuffix("\n")
                        note = NoteText.clean(ends ? String(note.dropLast()) : note)
                        if ends { dismiss() }
                    }
                if note.unicodeScalars.count > 150 {
                    Text(verbatim: "\(note.unicodeScalars.count) of 200").font(Letters.small).foregroundStyle(Ink.quiet)
                }
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(quick, id: \.self) { text in
                        Button {
                            note = text
                            dismiss()
                        } label: {
                            Text(text).font(Letters.plain).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(Space.l)
        }
        .scrollBounceBehavior(.basedOnSize)
        .presentationDetents([.height(320), .medium, .large])
        .onAppear { isWriting = true }
    }
}

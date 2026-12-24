// What stands on the deck for a few seconds after an answer.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// An answer can be taken back while its ring runs, a no explained, a yes ended after that, and an answer that
/// came to nothing leads to its card.
struct OutcomeBar: View {
    let deck: Deck
    let outcome: Outcome
    @State private var writes = false
    @Environment(\.approverClock) private var clock
    @Environment(\.dynamicTypeSize) private var typeSize

    private var card: Card { outcome.card }
    private var isBack: Bool { deck.isBack(outcome) || outcome.stage == .takingBack || outcome.end == .failed }
    private var isGood: Bool { outcome.verdict == .approve && !isBack && outcome.ended == nil }
    private var needsCare: Bool { isBack && outcome.stage != .takingBack && outcome.end != .back }

    var body: some View {
        let text = deck.text(outcome, now: clock.now())
        // Beside very large text there is no room for a button.
        let isLarge = typeSize.isAccessibilitySize
        let layout = isLarge ? AnyLayout(VStackLayout(alignment: .leading, spacing: Space.s)) : AnyLayout(HStackLayout(spacing: Space.m))
        layout {
            HStack(spacing: Space.m) {
                Image(systemName: isBack ? "arrow.uturn.backward" : isGood ? "checkmark" : "xmark")
                    .foregroundStyle(needsCare ? Ink.care : isBack ? Ink.quiet : isGood ? Ink.yes : Ink.no).accessibilityHidden(true)
                // The box may have a long name.
                ViewThatFits(in: .horizontal) {
                    Text(verbatim: text).lineLimit(1)
                    Text(verbatim: text).font(Letters.smallStrong).lineLimit(1)
                    Text(verbatim: text).font(Letters.smallStrong).lineLimit(3).minimumScaleFactor(0.8)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: Space.m) { offers }.lineLimit(1).fixedSize()
                .frame(maxWidth: isLarge ? .infinity : nil, alignment: .trailing)
        }
        .padding(.vertical, isLarge ? Space.m : 0)
        .buttonStyle(.plain).font(Letters.strong)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .padding(.horizontal, Space.l).frame(minHeight: Answers.height + 12)
        // The text of the card must not show through the text of the bar.
        .background(Ink.card.opacity(0.8), in: Capsule())
        .glassEffect(.regular.interactive(), in: .capsule)
        .transition(.move(edge: .bottom).combined(with: .opacity))
        .sheet(isPresented: $writes, onDismiss: { deck.endNote(outcome) }) {
            NoteSheet(note: Bindable(card).note, title: "Why not?", send: "Send")
        }
        .accessibilityElement(children: .contain)
        .onChange(of: text, initial: true) { AccessibilityNotification.Announcement(text).post() }
    }

    @ViewBuilder private var offers: some View {
        if deck.canShow(outcome) {
            Button("Show") { deck.show(card.id) }
        } else if outcome.stage == .undo {
            if deck.offersNote(outcome) { Button("Say why") { if deck.startNote(outcome) { writes = true } } }
            Button { deck.undo(outcome) } label: {
                HStack(spacing: Space.s) {
                    Drain(from: outcome.from, until: outcome.until, isHeld: outcome.isHeld)
                    Text("Undo")
                }
            }
        } else if deck.canEnd(outcome) {
            Button("End it") { deck.end(outcome) }.foregroundStyle(Ink.no)
        }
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

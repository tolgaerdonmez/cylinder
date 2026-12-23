import ApprovalProtocol
import ApproverCore
import Foundation
import Testing

@testable import ApproverUI

/// What stands on the iPhone's bar and in the last line of the Mac's list, word for word as the owner confirmed it
/// (openspec/changes/decision-undo/design.md, point 7).
struct BarState: Sendable, CustomTestStringConvertible {
    enum Then { case nothing, undo, note, counts }
    let testDescription: String
    var verdict = DecisionVerdict.deny
    var box = FixtureBox.answers
    var isSlow = false
    var isOlder = false
    var then = Then.nothing
    let text: String
    let offers: [String]

    static let everyOffer = ["Say why", "Undo", "End it", "Show"]
    static let all: [BarState] = [
        .init(testDescription: "after a no", text: "Denied", offers: ["Say why", "Undo"]),
        .init(testDescription: "after a yes", verdict: .approve, text: "Allowed", offers: ["Undo"]),
        .init(testDescription: "a yes that counts", verdict: .approve, then: .counts, text: "Allowed", offers: ["End it"]),
        .init(testDescription: "a no that counts", then: .counts, text: "Denied", offers: []),
        .init(testDescription: "a no, not at the box", box: .isAway, text: "Sent to devbox", offers: ["Say why", "Undo"]),
        .init(testDescription: "a yes, not at the box", verdict: .approve, box: .isAway, text: "Sent to devbox", offers: ["Undo"]),
        .init(testDescription: "taking back", isSlow: true, then: .undo, text: "Taking back…", offers: []),
        .init(testDescription: "taking back, box away", box: .isAway, then: .undo, text: "Taking back… waiting for devbox", offers: []),
        .init(testDescription: "too late, a yes", verdict: .approve, box: .isFaster, then: .undo, text: "Too late. Already allowed.", offers: ["End it"]),
        .init(testDescription: "too late, a no", box: .isFaster, then: .undo, text: "Too late. Already denied.", offers: []),
        .init(testDescription: "not taken back", box: .isRefused, then: .undo, text: "Could not take it back", offers: ["Show"]),
        .init(testDescription: "a note", then: .note, text: "Denied, with a note", offers: ["Undo"]),
        .init(testDescription: "a note, too late", box: .isFaster, then: .note, text: "Denied. The note came too late.", offers: []),
        .init(testDescription: "an older box, a no", isOlder: true, text: "Denied", offers: []),
        .init(testDescription: "an older box, a yes", verdict: .approve, isOlder: true, text: "Allowed", offers: ["End it"]),
    ]

    /// Of `devbox`, with nothing to tick.
    @MainActor var request: RequestModel { Fixtures.fixed.wordRequest.undoable(for: isOlder ? nil : .seconds(60)) }

    /// Gives the answer and does what comes after it, until the bar says its last word.
    @MainActor func play(_ answering: Answering, _ decision: FixtureDecision) async {
        (decision.box, decision.isSlow) = (box, isSlow)
        let card = answering.current!
        if verdict == .approve { answering.ask(card) } else { answering.refuse(card) }
        await until { answering.outcome != nil }
        guard let outcome = answering.outcome else {
            Issue.record("no answer")
            return
        }
        switch then {
        case .nothing: break
        case .undo: answering.undo(outcome)
        case .note:
            #expect(answering.startNote(outcome))
            outcome.card.note = "ask for less"
            answering.endNote(outcome)
        case .counts: decision.count()
        }
        await until { answering.text(outcome, now: Fixtures.fixed.now) == text && !outcome.isQuiet && !outcome.isHeld && (then != .counts || outcome.stage == .sent) }
    }

    @MainActor private func until(_ isSo: () -> Bool) async {
        for _ in 0..<1000 where !isSo() { try? await Task.sleep(for: .milliseconds(3)) }
    }

    /// In the order in which VoiceOver finds them.
    func check(_ spoken: [String]) {
        #expect(spoken.contains(text), "\(spoken)")
        #expect(Self.everyOffer.filter { name in spoken.contains(name) } == offers, "\(spoken)")
    }
}

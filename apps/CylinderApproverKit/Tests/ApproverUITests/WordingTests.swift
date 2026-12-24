import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient
import Testing

@testable import ApproverUI

@Suite struct WordingTests {
    private let fixtures = Fixtures.fixed
    private var now: Date { fixtures.now }

    @Test func times() {
        func left(_ seconds: Double) -> String { Wording.timeLeft(until: now.addingTimeInterval(seconds), now: now) }
        #expect(left(52 * 60) == "52 min left" && left(40) == "40 s left" && left(3 * 3600 + 60) == "3 h left")
        #expect(left(3569) == "59 min left" && left(3570) == "1 h left" && left(3599) == "1 h left")
        #expect((0..<200_000).allSatisfy { !Wording.short(Double($0)).hasPrefix("0 ") || $0 == 0 })
        #expect(left(5 * 86_400) == "5 days left" && left(0) == "Ended" && left(-5) == "Ended")
        #expect(Wording.ago(now.addingTimeInterval(-10), now: now) == "just now")
        #expect(Wording.ago(now.addingTimeInterval(-240), now: now) == "4 min ago")
        #expect(Wording.span(.seconds(3600)) == "1 hour" && Wording.span(.seconds(7 * 86_400)) == "7 days")
        #expect(Wording.span(.seconds(300)) == "5 minutes" && Wording.span(.seconds(24 * 3600)) == "24 hours")
    }

    /// "Within seconds" only while the hub has the token; else what is missing.
    @Test func whetherARequestArrivesAtOnce() throws {
        let on = try #require(Wording.reach(.on))
        #expect(on.contains("within seconds") && on.contains("not what it is about"))
        let gaps: [PushGap] = [.build, .hub, .system]
        let late = gaps.compactMap { Wording.reach(.off($0)) }
        #expect(late.count == 3 && Set(late).count == 3)
        #expect(late.allSatisfy { $0.contains("late") && !$0.contains("within seconds") })
        #expect(Wording.reach(.unknown) == nil && Wording.reach(.notNeeded) == nil)
    }

    @Test func theLifetime() {
        func grant(idle: Int64, most: Int64) -> GrantSubject {
            GrantSubject(
                grant: "g_1", profile: nil, repos: [], mode: "user", idleTtlMs: idle * 3_600_000,
                maxTtlMs: most * 3_600_000)
        }
        #expect(
            Wording.lifetime(grant(idle: 1, most: 8), shortenedTo: nil) == "Ends 1 hour after last use, 8 hours at most")
        #expect(Wording.lifetime(grant(idle: 24, most: 2), shortenedTo: nil) == "Ends after 2 hours")
        #expect(Wording.lifetime(grant(idle: 1, most: 8), shortenedTo: .seconds(3600)) == "Ends after 1 hour")
    }

    /// Every state of design.md says something, and no two of one kind say the same.
    @Test func everyStateHasItsOwnWords() {
        func titles(_ messages: [Message?]) -> [String] { messages.compactMap { $0.map { "\($0.title) \($0.lines)" } } }
        let outcomes = fixtures.allDecisionPhases.map { Wording.outcome($0.phase, box: "devbox", now: now) }
        #expect(outcomes.count { $0 == nil } == 4)  // Loading, open, and the two that are on their way.
        for messages in [
            titles(outcomes), titles(fixtures.allHubProblems.map { Wording.problem($0.problem, now: now) }),
            titles(fixtures.allDecisionNotices.map { Wording.notice($0.notice) }),
            titles(fixtures.allGrantEndings.map { Wording.ending($0.ending, box: "devbox", now: now) }),
            titles(fixtures.allUnpairedReasons.map { Wording.unpaired($0.reason) }),
            titles(
                fixtures.allPairingPhases.map { phase in
                    if case .failed(let failure) = phase.phase { Wording.pairing(failure, now: now) } else { nil }
                }),
        ] {
            #expect(!messages.isEmpty && Set(messages).count == messages.count)
        }
    }

    /// "Approved" here only for this device's own signature; anything else names who it was.
    @Test func whoDecided() {
        let elsewhere = Wording.outcome(
            .decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false), box: "devbox", now: now)
        #expect(elsewhere?.title == "Already decided" && elsewhere?.lines.first?.hasPrefix("Approved on mac") == true)
        #expect(elsewhere?.lines.last == "Nothing was sent from this device.")
        let dropped = Wording.outcome(
            .decidedElsewhere(fixtures.deniedAtTerminal, answerDropped: true), box: "devbox", now: now)
        #expect(dropped?.lines.last == "Your answer came later and did not count.")
    }

    /// Before it counts nobody says "Approved" or "Denied" without that, and "taken back" only the box says.
    @Test func whatDoesNotCountYet() {
        for (receipt, title) in [(fixtures.approvedReceipt, "Approved, not final yet"), (fixtures.deniedReceipt, "Denied, not final yet")] {
            #expect(Wording.outcome(.held(receipt), box: "devbox", now: now)?.title == title)
            for phase in [DecisionPhase.held(receipt), .waitingForBox(receipt, boxLastSeen: now)] {
                #expect(Wording.takingBack(phase, box: "devbox", now: now)?.title == "Taking back, waiting for devbox")
            }
            #expect(Wording.takingBack(.decidedHere(receipt), box: "devbox", now: now) == Wording.outcome(.decidedHere(receipt), box: "devbox", now: now))
        }
        #expect(Wording.takingBack(.open, box: "devbox", now: now) == nil)
        let late = DecisionReceipt(decision: .deny, at: now, digest: "", grant: nil, noteIsLost: true)
        #expect(Wording.outcome(.decidedHere(late), box: "devbox", now: now)?.lines.last == "Your note came too late. The agent did not get it.")
    }

    @Test func aNameInACommandIsOneWord() {
        #expect(Wording.shellWord("phone") == "phone")
        #expect(Wording.shellWord("old phone") == "'old phone'")
        #expect(Wording.shellWord("x; rm -rf ~") == "'x; rm -rf ~'")
        #expect(Wording.shellWord("it's $(id)") == "'it'\\''s $(id)'")
        #expect(Wording.shellWord("--all") == "'--all'" && Wording.shellWord("") == "''")
    }
}

/// WCAG 2: 4.5 to 1 for text, 7 to 1 with more contrast; 3 to 1 for symbols.
@Suite struct ToneTests {
    private func luminance(_ colour: Tone.RGB) -> Double {
        func linear(_ part: Double) -> Double { part <= 0.04045 ? part / 12.92 : pow((part + 0.055) / 1.055, 2.4) }
        return 0.2126 * linear(colour.red) + 0.7152 * linear(colour.green) + 0.0722 * linear(colour.blue)
    }
    private func contrast(_ a: Tone.RGB, _ b: Tone.RGB) -> Double {
        let (x, y) = (luminance(a), luminance(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    @Test(arguments: [false, true], [false, true]) func textCanBeRead(dark: Bool, moreContrast: Bool) {
        func rgb(_ tone: Tone) -> Tone.RGB { tone.rgb(dark: dark, moreContrast: moreContrast) }
        // The Mac's dark window is not black.
        let background = Tone.RGB(dark ? 0x1E1E1E : 0xFFFFFF)
        let text = moreContrast ? 7.0 : 4.5
        #expect(contrast(rgb(.dangerFill), Tone.RGB(0xFFFFFF)) >= text)
        for (tone, tint) in [(Tone.danger, Tone.dangerTint), (.caution, .cautionTint)] {
            #expect(contrast(rgb(tone), background) >= text, "\(tone)")
            #expect(contrast(rgb(tone), rgb(tint)) >= text, "\(tone) on its tint")
        }
        #expect(contrast(rgb(.good), background) >= 3)
    }

    /// The hub answers on this Mac, so the warning about the phone never says that it does not.
    @Test func thePhoneWarningDoesNotContradictItself() {
        for (name, problem) in Fixtures.fixed.allHubProblems {
            let message = Wording.phoneCannotReach(problem, now: Fixtures.fixed.now)
            let text = message.lines.joined(separator: " ")
            #expect(message.lines.count == 1 && !text.isEmpty, "\(name)")
            for wrong in ["not running", "cannot be used", "Your Mac does not answer"] {
                #expect(!text.contains(wrong), "\(name)")
            }
        }
    }

    #if os(macOS)
    @Test @MainActor func theMenuBarItemIsSpoken() {
        func spoken(_ pending: Int, _ hasDangerous: Bool) -> String {
            MenuBarLabel.spoken(MenuBarState(pending: pending, hasDangerous: hasDangerous))
        }
        #expect(spoken(0, false) == "Cylinder Approver, nothing waits")
        #expect(spoken(1, false) == "Cylinder Approver, 1 request waiting")
        #expect(spoken(1, true) == "Cylinder Approver, 1 high-risk request waiting")
        #expect(spoken(3, true) == "Cylinder Approver, 3 requests waiting, at least one of them high-risk")
    }
    #endif
}

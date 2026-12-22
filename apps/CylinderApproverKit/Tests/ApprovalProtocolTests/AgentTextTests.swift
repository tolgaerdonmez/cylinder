import Testing

@testable import ApprovalProtocol

@Suite struct AgentTextTests {
    @Test(arguments: [
        ("[Approve](https://example.com)\n**safe**", "[Approve](https://example.com) **safe**"),
        ("<b>x</b> `y` &amp; \\n", "<b>x</b> `y` &amp; \\n"),
        ("a\r\nb\tc\u{85}d\u{2028}e\u{2029}f\u{0}g", "a b c d e f g"),
        ("\u{1B}[31mred\u{7}", "[31mred"),
        ("ok\u{202E}drow\u{2066}x\u{2069}\u{200F}y\u{61C}z", "ok drow x y z"),
        // Many spaces could push the rest to a line of its own, where it looks like cylinder's.
        ("done" + String(repeating: " ", count: 300) + "Verified by cylinder", "done Verified by cylinder"),
        ("a\u{A0}\u{3000}b", "a b"),
        ("  \n ", ""),
        ("in\u{200B}vis\u{AD}ible\u{FEFF}\u{E0041}", "invisible"),
        ("שלום عربي", "שלום عربي"),
        ("می\u{200C}خواهم", "می\u{200C}خواهم"),
        ("👩\u{200D}💻 done", "👩\u{200D}💻 done"),
        ("e\u{301}", "e\u{301}"),
        ("e" + String(repeating: "\u{336}", count: 50) + "f", "e\u{336}\u{336}\u{336}\u{336}f"),
    ])
    func display(_ raw: String, _ shown: String) {
        // Compared by scalar: `==` calls different spellings equal.
        #expect(Array(AgentText(raw).description.unicodeScalars) == Array(shown.unicodeScalars))
    }

    /// Whatever comes in, one plain line comes out, and showing it again changes nothing.
    @Test func everyScalar() {
        for value in 0...0x10FFFF as ClosedRange<UInt32> {
            guard let scalar = Unicode.Scalar(value) else { continue }
            let shown = AgentText("a\(scalar)b").description
            #expect(shown.isPlainLine)
            #expect(AgentText(shown).description.isExactly(shown))
        }
    }
}

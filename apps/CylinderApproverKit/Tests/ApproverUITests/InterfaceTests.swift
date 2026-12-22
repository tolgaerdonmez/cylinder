import ApprovalProtocol
import ApproverCore
import SwiftUI
import Testing

@testable import ApproverUI

@MainActor
@Suite struct InterfaceTests {
    @Test func agentTextRenders() {
        let what = AgentExplanation(Fixtures.longExplanation).what
        #expect(ImageRenderer(content: AgentTextView(what).frame(width: 300)).cgImage != nil)
    }
}

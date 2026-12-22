// ApproverUI holds the views both apps share. Step 7 designs them, so this file fixes only what
// they are built on, not which screens exist or how they are arranged:
//
// - A view reads `any SessionProviding`, or one of the providers under it, and never a hub type
//   that could decide anything.
// - Previews and tests use `Fixtures` and `FixtureSession` of ApproverCore, in every state they
//   list.
// - `AgentText` is shown with `AgentTextView`, nothing else.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// Shows text an agent wrote: verbatim, with no link or markup, all of it.
///
/// Step 7 gives it the look that sets it apart from cylinder's own text; the caller adds the label
/// that says whose words these are.
public struct AgentTextView: View {
    private let text: AgentText
    public init(_ text: AgentText) { self.text = text }

    public var body: some View {
        Text(verbatim: text.description)
            .fixedSize(horizontal: false, vertical: true)
    }
}

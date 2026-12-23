// What every screen of a request obeys, on both platforms.
import ApprovalProtocol
import ApproverCore

extension RequestModel {
    /// The content that may be shown: only of a request that verifies. The views read this and never
    /// `content`.
    var verifiedContent: RequestContent? { failure == nil ? content : nil }
}

/// The note to the agent: one plain line of at most 200 characters. What does not fit is not taken.
enum NoteText {
    static func clean(_ typed: String) -> String {
        if DecisionNote.isAllowed(typed) { return typed }
        var scalars = String.UnicodeScalarView()
        for scalar in typed.unicodeScalars {
            let text = String(scalar)
            scalars.append(DecisionNote.isAllowed(text) ? scalar : " ")
        }
        var clean = String(scalars)
        while !DecisionNote.isAllowed(clean), !clean.isEmpty { clean.removeLast() }
        return clean
    }

    /// `nil` when there is nothing to send.
    static func toSend(_ note: String) -> String? {
        let text = clean(note).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }
}

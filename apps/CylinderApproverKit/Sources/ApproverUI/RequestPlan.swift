// What a request screen shows and in which order, without a view. The screens draw exactly this.
import ApprovalProtocol
import ApproverCore

extension RequestModel {
    /// The content that may be shown: only of a request that verifies. The views read this and never
    /// `content`.
    var verifiedContent: RequestContent? { failure == nil ? content : nil }
}

struct RequestPlan: Equatable {
    enum Part: Hashable {
        /// Opaque, with the word "Strong" or "High-risk". Always first.
        case danger
        /// How it ended, or where the answer is.
        case outcome
        case notVerified
        case update
        case elsewhere
        /// A box refused an earlier answer.
        case refusedBefore
        /// Who asks: what the agent claims and what the box saw, apart, and whether the box is advisory.
        case requester
        /// cylinder's one line.
        case summary
        /// The agent's explanation.
        case words
        case capabilities
        case risks
        /// How long, and what the owner may add to an approval.
        case terms
        case note
    }

    enum Actions: Equatable {
        /// Deny in the place where approve is otherwise.
        case dangerous
        case normal
        case denyOnly
        case sendAgain
        /// It is over.
        case close
        case none
    }

    let parts: [Part]
    let actions: Actions

    init(_ request: RequestModel?, _ phase: DecisionPhase) {
        let canStillDecide: Bool
        switch phase {
        case .open, .working: canStillDecide = true
        case .loading:
            (parts, actions) = ([], .none)
            return
        default: canStillDecide = false
        }

        guard let request else {
            parts = canStillDecide ? [] : [.outcome]
            actions = canStillDecide ? .none : .close
            return
        }

        var parts: [Part] = canStillDecide ? [] : [.outcome]
        if let content = request.verifiedContent {
            if canStillDecide {
                if request.isDangerous { parts.append(.danger) }
                if !request.isSupported { parts.append(.update) }
                if case .elsewhere = request.decidability { parts.append(.elsewhere) }
                if request.lastRefusal != nil { parts.append(.refusedBefore) }
            }
            parts.append(.requester)
            if !request.isDangerous || !canStillDecide { parts.append(.summary) }
            parts.append(.words)
            let facts: [Part] = [
                content.risks.isEmpty ? nil : .risks, content.capabilities.isEmpty ? nil : .capabilities,
            ].compactMap { $0 }
            // What is ticked comes last on a dangerous request, so that nobody gets to approve past
            // the risk lines.
            parts += request.isDangerous ? facts : facts.reversed()
            if content.grant != nil { parts.append(.terms) }
            if canStillDecide, request.canDeny { parts.append(.note) }
        } else {
            parts.append(.notVerified)
        }
        self.parts = parts

        actions =
            switch phase {
            case .notDelivered: .sendAgain
            case _ where !canStillDecide: .close
            case _ where request.canApprove: request.isDangerous ? .dangerous : .normal
            case _ where request.canDeny: .denyOnly
            default: .none
            }
    }

    /// The first of cylinder's facts, which has its heading.
    var firstFact: Part? { parts.first { $0 == .risks || $0 == .capabilities } }

    /// On a wide screen the agent's words stand left and cylinder's facts right, under what is above both.
    var columns: (top: [Part], agent: [Part], facts: [Part]) {
        let agent: Set<Part> = [.requester, .words]
        let facts: Set<Part> = [.summary, .capabilities, .risks, .terms]
        return (
            parts.filter { !agent.contains($0) && !facts.contains($0) && $0 != .note },
            parts.filter(agent.contains), parts.filter { facts.contains($0) && $0 != .summary }
        )
    }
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

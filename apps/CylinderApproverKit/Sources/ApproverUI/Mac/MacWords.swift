#if os(macOS)
// What the Mac says about a request: one quiet line while it is closed, and a short paragraph when it is open.
import ApprovalProtocol
import ApproverCore
import Foundation

extension Words {
    struct Sentence: Equatable {
        let text: String
        /// Speaks against a yes, so it is orange.
        var isCare = false
    }

    // MARK: A closed line

    /// The gravest thing it asks for, whatever the order of the request, and how many more there are. Always
    /// cylinder's or this app's words, never an agent's.
    static func line(_ drawn: Drawn?) -> (what: String, more: Int) {
        guard let drawn else { return ("A request", 0) }
        guard let content = drawn.content else { return ("A request that cannot be checked", 0) }
        guard drawn.request.isSupported else { return ("A request this app does not know", 0) }
        return line(drawn.own.map { content.capabilities[$0] }) ?? ("A request that names no access", 0)
    }

    static func line(_ things: [RequestedCapability]) -> (what: String, more: Int)? {
        gravest(things).map { ($0.text, things.count - 1) }
    }

    /// `Change code in acme/app and 2 more`.
    static func line(_ things: [RequestedCapability], or title: String) -> String {
        line(things).map { $0.what + ($0.more > 0 ? " and \($0.more) more" : "") } ?? title
    }

    private static func gravest(_ things: [RequestedCapability]) -> RequestedCapability? {
        func weight(_ thing: RequestedCapability) -> Int {
            let access = switch thing.access { case .read: 0; case .write: 3; default: 6 }
            return access + (thing.verdict == .strong || thing.verdict == .deny ? 2 : 0) + (thing.labels.isEmpty ? 0 : 1)
        }
        // The first of the gravest: `max` would take the last.
        return things.reversed().max { weight($0) < weight($1) }
    }

    /// Whether a closed line has the sign: cylinder calls the request strong or high-risk or says something
    /// dangerous about it, or this app cannot say in plain words what a yes would give.
    static func asksForLook(_ drawn: Drawn?) -> Bool {
        guard let drawn, let content = drawn.content, drawn.request.isSupported, !content.capabilities.isEmpty else { return true }
        return drawn.request.isDangerous || moreRisks(content).contains { $0.level == .danger }
            || content.capabilities.contains { $0.hasNoWords || $0.hasUnknownAccess }
            || Choices.signsForTheMachine && (drawn.request.boxIsEnforced == false || content.requester.observed == nil)
    }

    // MARK: An open request

    /// Everything about one thing that its name and the paragraph do not say. `nil`: nothing.
    static func beside(_ thing: RequestedCapability, isOnlyOne: Bool) -> Sentence? {
        var parts: [String] = []
        if thing.hasNoWords { parts.append("cylinder has no words for this one.") }
        // Of several each one says what it can do. For a single one the paragraph does.
        if !isOnlyOne || thing.hasUnknownAccess { parts.append(access(thing.access) + ".") }
        if !thing.labels.isEmpty { parts.append("You labelled it \(Wording.list(thing.labels.map { "“\($0)”" })).") }
        if thing.verdict == .deny { parts.append("Your rules deny it.") }
        return parts.isEmpty
            ? nil : Sentence(text: parts.joined(separator: " "), isCare: thing.hasNoWords || thing.hasUnknownAccess || thing.verdict == .deny)
    }

    /// What it can do and for how long, when it ends, where it runs, and what speaks against it.
    static func paragraph(_ drawn: Drawn, _ lifetime: Duration?) -> [Sentence] {
        guard let content = drawn.content else { return [] }
        let own = drawn.own, request = drawn.request, box = request.box
        // "Can change things for up to 7 days", or only "For up to 7 days" below several that say it themselves.
        let one = own.count == 1 ? "\(access(content.capabilities[own[0]].access)) " : ""
        func whole(_ text: String) -> Sentence { Sentence(text: (one + text).asSentence + ".") }
        var sentences: [Sentence] = []
        if let offer = request.scopes {
            switch drawn.scope {
            case .once?: sentences.append(whole("in this run only, for \(Wording.span(offer.onceLimit)) at most"))
            case .job?: sentences.append(whole("until the job ends, for \(Wording.span(lifetime ?? offer.jobLimit)) at most"))
            default: sentences.append(Sentence(text: ends(drawn, lifetime)))
            }
        } else if let grant = content.grant {
            let longest = lifetime ?? .milliseconds(grant.maxTtlMs), idle = Duration.milliseconds(grant.idleTtlMs)
            sentences.append(whole("for up to \(Wording.span(longest))"))
            if idle < longest { sentences.append(Sentence(text: "Ends \(Wording.span(idle)) after last use.")) }
        }
        if let seen = content.requester.observed {
            let who = seen.user.map { "user \($0)" } ?? seen.uid.map { "user \($0)" } ?? "a user without a name"
            sentences.append(Sentence(text: "On \(box), as \(who)."))
            if seen.via == "env" { sentences.append(Sentence(text: "\(box) has only the agent’s word for who it is.", isCare: true)) }
        } else {
            sentences.append(Sentence(text: "On \(box)."))
            sentences.append(Sentence(text: "\(box) could not see who asks.", isCare: true))
        }
        if request.boxIsEnforced == false {
            sentences.append(Sentence(text: "Agents on \(box) could do this without asking.", isCare: true))
        }
        // It may go while he reads it.
        if content.tier == .word { sentences.append(Sentence(text: "Your orchestrator may answer it too.")) }
        return sentences
    }

    /// Only for the request of a running job.
    static func run(_ drawn: Drawn) -> String? {
        guard let offer = drawn.request.scopes, let content = drawn.content else { return nil }
        return [
            content.command == nil ? "The agent picks what it runs." : nil,
            Wording.unchecked(drawn.scope, isEnforced: drawn.request.boxIsEnforced),
            offer.isSent ? nil : "Your hub is older and can only pass on one run.",
        ].compactMap { $0 }.joined(separator: " ")
    }

    /// Above the two answers: why neither works now.
    static func cutOff(_ block: Block?) -> String? {
        switch block {
        case .connecting?: "Connecting…"
        case .notConnected?: "Not connected, so nothing can be answered."
        default: nil
        }
    }
}

extension RequestedCapability {
    /// cylinder shows the bare name of what it cannot describe.
    var hasNoWords: Bool { text == capability }
    var hasUnknownAccess: Bool { ![.read, .write, .admin].contains(access) }
}

extension String {
    fileprivate var asSentence: String { prefix(1).uppercased() + dropFirst() }
}
#endif

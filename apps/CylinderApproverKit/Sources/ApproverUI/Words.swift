// What a request says in cylinder's name, beside `Wording`: facts to plain words. For both apps.
import ApprovalProtocol
import ApproverCore
import Foundation

enum Words {
    // MARK: One thing it may do

    /// What it can do with it, and the owner's own labels: cylinder's risk lines without the codes.
    static func risk(_ capability: RequestedCapability) -> String {
        var parts: [String] = []
        if capability.text == capability.capability { parts.append("cylinder has no words for this one.") }
        parts.append(access(capability.access) + ".")
        if !capability.labels.isEmpty {
            parts.append("You labelled it \(Wording.list(capability.labels.map { "“\($0)”" })).")
        }
        if capability.verdict == .deny { parts.append("Your rules deny it.") }
        return parts.joined(separator: " ")
    }

    static func needsCare(_ capability: RequestedCapability) -> Bool {
        ![.auto, .word].contains(capability.verdict) || ![.read, .write].contains(capability.access)
            || !capability.labels.isEmpty
    }

    static func access(_ access: Access?) -> String {
        switch access {
        case .admin?: "Full control"
        case .write?: "Can change things"
        case .read?: "Can only read"
        case nil: "Names nothing it may do"
        default: "Access of an unknown kind"
        }
    }

    /// Over what it asks for: what a yes would do, or what to tick first.
    static func whatAYesDoes(_ drawn: Drawn, _ content: RequestContent) -> String {
        let isPart = drawn.request.partial != nil
        guard drawn.hasTicks else {
            return content.capabilities.count > 1 && !isPart ? "A yes lets it do all of this:" : "A yes lets it:"
        }
        if !isPart { return "Tick each one. It is all or nothing:" }
        return drawn.answer.tickable > 1 ? "Tick what you allow, the rest is refused:" : "Tick to allow:"
    }

    /// The risk lines that say more than the things on the card do. The others repeat an access or a label,
    /// which stands with its thing already.
    static func moreRisks(_ content: RequestContent) -> [RiskModel] {
        let accesses = Set(content.capabilities.map(\.access))
        return content.risks.filter { risk in
            if risk.text.hasPrefix("admin access: ") { return !accesses.contains(.admin) }
            if risk.text.hasPrefix("write access: ") { return !accesses.contains(.write) }
            if risk.text.hasPrefix("labelled ") {
                return !content.labels.contains { risk.text.hasPrefix("labelled \($0): ") }
            }
            return risk.level != .info
        }
    }

    // MARK: The whole request

    static func title(_ request: RequestModel?) -> String {
        guard let request, let content = request.verifiedContent else { return "Request" }
        return request.isDangerous ? "\(Wording.dangerName(content.tier)) request" : "Request"
    }

    /// Over everything the agent wrote and always in view, so that no long text can push it off the card:
    /// `Full control, up to 30 days`.
    static func stake(_ drawn: Drawn, _ lifetime: Duration?) -> String {
        guard let content = drawn.content else { return "" }
        let most = access(content.highestAccess)
        if let offer = drawn.request.scopes {
            return switch drawn.scope {
            case .once?: "\(most), for one run"
            case .job?: "\(most), up to \(Wording.span(lifetime ?? offer.jobLimit))"
            default: most
            }
        }
        guard let grant = content.grant else { return most }
        return "\(most), up to \(Wording.span(lifetime ?? .milliseconds(grant.maxTtlMs)))"
    }

    /// `Ends 24 hours after last use, 7 days at most.`
    static func ends(_ drawn: Drawn, _ lifetime: Duration?) -> String {
        guard let grant = drawn.content?.grant else { return "" }
        guard let offer = drawn.request.scopes else { return Wording.lifetime(grant, shortenedTo: lifetime) + "." }
        return Wording.lifetime(offer, drawn.scope, shortenedTo: lifetime) + "."
    }

    /// Who the box saw.
    static func seen(_ request: RequestModel) -> String {
        guard let requester = request.verifiedContent?.requester else { return "On \(request.box)." }
        guard let seen = requester.observed else { return "On \(request.box). It could not see who asks." }
        let who = seen.user.map { "user \($0)" } ?? seen.uid.map { "user \($0)" } ?? "a user without a name"
        return switch seen.via {
        case "env"?: "On \(request.box), \(who), by its own word only."
        case "orchestrator"?: "On \(request.box), \(who), your orchestrator."
        default: "On \(request.box), \(who)."
        }
    }

    // MARK: Answering

    /// `Approve`, or `Allow 2 of 3` when something is refused.
    static func yes(_ drawn: Drawn?) -> String {
        guard let drawn, drawn.isPartial else { return "Approve" }
        return "Allow \(drawn.answer.ticked) of \(drawn.answer.tickable)"
    }

    /// After it arrived. Only the hub has it while its box is away.
    @MainActor static func done(_ card: Card) -> String {
        if case .waitingForBox = card.phase { "Sent" } else { done(card.drawn) }
    }

    static func done(_ drawn: Drawn?) -> String {
        guard let drawn, drawn.isPartial else { return "Approved" }
        return "Allowed \(drawn.answer.ticked) of \(drawn.answer.tickable)"
    }

    static func held(_ block: Block?, _ request: RequestModel?) -> String {
        switch block {
        case .nothingAllowed?: "Tick what you allow first"
        case .ticksMissing(let count)?: count == 1 ? "One tick is missing" : "Tick all \(count) first"
        case .scope?: "Pick how long first"
        case .denyOnly?: "This can only be denied"
        case .elsewhere?: "Not on this \(device)"
        case .tooSoon?: "Too quick. Read it first."
        case .connecting?: "Connecting…"
        case .notConnected?: "Not connected"
        case .pairAgain?: "Pair again to approve"
        case .signed?: "It is signed already"
        case .nothingToDecide?: "Nothing to decide"
        // Only a hold does it now.
        case nil: "Hold it a moment"
        }
    }

    /// On the edge of a card that came back. `nil`: the card says it itself, or a note above the deck does.
    static func notApproved(_ notice: DecisionNotice) -> String? {
        switch notice {
        case .presenceCancelled: "Not approved. You stopped it."
        case .presenceFailed: "Not approved. It did not recognise you."
        case .changed, .biometryChanged, .refused: nil
        }
    }

    static let notDenied = "Not denied. Nothing was sent."

    #if os(macOS)
    static let device = "Mac"
    static let settingsPlace = "in the settings"
    static let notEnded = "Not ended. Look at who has access."
    #else
    static let device = "iPhone"
    static let settingsPlace = "under the key, in Settings"
    static let notEnded = "Not ended. Look under the key."
    #endif

    /// What keeps him from a yes, where it can be said in two words.
    static func missing(_ readiness: ApprovalReadiness?) -> String? {
        switch readiness {
        case .nothingAllowed?: "Tick first"
        case .unconfirmed(let missing)?: missing.count == 1 ? "One more tick" : "Tick \(missing.count)"
        case .noScopePicked?: "Pick how long"
        case .pairAgain?: "Pair again"
        default: nil
        }
    }

    /// `4 min`, and `under a minute` at the end.
    static func remembered(until end: Date, now: Date) -> String {
        let seconds = end.timeIntervalSince(now)
        return seconds < 60 ? "under a minute" : "\(Int((seconds / 60).rounded(.up))) min"
    }
}

extension AgentText? {
    /// A name the agent gave itself, always in quotation marks and kept apart from our own line.
    var quoted: String {
        guard let self, !self.description.isEmpty else { return "An unnamed agent" }
        return "\u{2068}“\(self.description)”\u{2069}"
    }
}

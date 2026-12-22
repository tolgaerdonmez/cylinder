// What the app itself says, in one place: plain functions from facts to words, so tests can read them.
import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient

/// A state to say something about: a symbol, a title and what to do.
struct Message: Hashable {
    enum Look: Hashable { case good, neutral, caution, danger }
    let look: Look
    let symbol: String
    let title: String
    var lines: [String] = []
    /// For a terminal on the Mac.
    var command: String?
}

enum Wording {
    // MARK: Times

    /// English like the rest of the app, with the hours as the owner's region writes them.
    static let locale: Locale = {
        var parts = Locale.Components(languageCode: .english, languageRegion: Locale.current.region)
        parts.hourCycle = Locale.current.hourCycle
        return Locale(components: parts)
    }()

    /// From here on the time that is left is red.
    static let urgentBelow: TimeInterval = 15 * 60

    /// `40 s`, `41 min`, `23 h`, `6 days`.
    static func short(_ seconds: TimeInterval) -> String {
        switch seconds {
        case ..<60: "\(max(0, Int(seconds))) s"
        case ..<3570: "\(Int((seconds / 60).rounded())) min"
        // From 59:30 on it is an hour, not 0.
        case ..<(48 * 3600): "\(max(1, Int(seconds / 3600))) h"
        default: "\(Int(seconds / 86_400)) days"
        }
    }

    static func timeLeft(until end: Date, now: Date) -> String {
        let seconds = end.timeIntervalSince(now)
        return seconds <= 0 ? "Ended" : "\(short(seconds)) left"
    }

    static func ago(_ date: Date, now: Date) -> String {
        let seconds = now.timeIntervalSince(date)
        return seconds < 90 ? "just now" : "\(short(seconds)) ago"
    }

    /// `9:12`, `Yesterday 16:40`, `12 Dec 16:40`.
    static func moment(_ date: Date, now: Date) -> String {
        let time = date.formatted(Date.FormatStyle(locale: locale).hour().minute())
        let calendar = Calendar.current
        if calendar.isDate(date, inSameDayAs: now) { return time }
        if let before = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(date, inSameDayAs: before) {
            return "Yesterday \(time)"
        }
        return "\(day(date)) \(time)"
    }

    static func day(_ date: Date) -> String { date.formatted(Date.FormatStyle(locale: locale).day().month(.abbreviated)) }

    /// `at 9:12`, `yesterday at 16:40`, `on 12 Dec at 16:40`.
    static func atMoment(_ date: Date, now: Date) -> String {
        let time = date.formatted(Date.FormatStyle(locale: locale).hour().minute())
        let calendar = Calendar.current
        if calendar.isDate(date, inSameDayAs: now) { return "at \(time)" }
        if let before = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(date, inSameDayAs: before) {
            return "yesterday at \(time)"
        }
        return "on \(day(date)) at \(time)"
    }

    /// `5 minutes`, `1 hour`, `36 hours`, `7 days`.
    static func span(_ duration: Duration) -> String {
        let minutes = Int(duration.components.seconds / 60)
        func count(_ number: Int, _ unit: String) -> String { "\(number) \(unit)\(number == 1 ? "" : "s")" }
        if minutes >= 48 * 60, minutes % 1440 == 0 { return count(minutes / 1440, "day") }
        if minutes >= 60, minutes % 60 == 0 { return count(minutes / 60, "hour") }
        if minutes >= 120 { return "\(minutes / 60) h \(minutes % 60) min" }
        return count(minutes, "minute")
    }

    static func lifetime(_ grant: GrantSubject, shortenedTo shorter: Duration?) -> String {
        let longest = Duration.milliseconds(grant.maxTtlMs)
        let idle = Duration.milliseconds(grant.idleTtlMs)
        let end = shorter ?? longest
        return idle < end
            ? "Ends \(span(idle)) after last use, \(span(end)) at most" : "Ends after \(span(end))"
    }

    /// Of a job's request. Nothing picked: both, so that nothing looks decided.
    static func lifetime(_ offer: ScopeOffer, _ scope: GrantScope?, shortenedTo shorter: Duration?) -> String {
        let once = "when it exits, after \(span(offer.onceLimit)) at most"
        let job = "with the job, after \(span(shorter ?? offer.jobLimit)) at most"
        switch scope {
        case .once?: return "Ends \(once)"
        case .job?: return "Ends \(job)"
        default:
            let ends = [(GrantScope.once, once), (.job, job)].filter { offer.choices.contains($0.0) }.map(\.1)
            return "Ends " + ends.joined(separator: "; or ")
        }
    }

    // MARK: Codes

    static func scope(_ scope: GrantScope) -> String {
        switch scope {
        case .once: "Only this run"
        case .job: "Until the job ends"
        default: scope.rawValue
        }
    }

    /// What cylinder does not do, in the place where one could think that it does. The limit is named
    /// only where cylinder holds it.
    static func unchecked(_ scope: GrantScope?, isEnforced: Bool?) -> String {
        scope == .once && isEnforced == true
            ? "cylinder limits this to one run. It does not check which command runs."
            : "cylinder does not check which command runs."
    }

    static func tier(_ tier: Tier) -> String {
        switch tier {
        case .auto: "automatic"
        // Who may decide it. `strong` is only the owner's.
        case .word: "you or orchestrator"
        case .strong: "strong"
        case .deny: "denied"
        default: tier.rawValue
        }
    }

    static func list(_ names: [String], _ joint: String = "and") -> String {
        guard let last = names.last, names.count > 1 else { return names.first ?? "" }
        return names.dropLast().joined(separator: ", ") + " \(joint) " + last
    }

    static func count(_ number: Int, _ one: String, _ many: String? = nil) -> String {
        "\(number) \(number == 1 ? one : many ?? one + "s")"
    }

    /// Who gave an answer or a grant. `nil` when nobody decided.
    static func decided(_ verb: String, by: DecidedBy?, device: String?) -> String? {
        switch by {
        case .device?: device.map { "\(verb) on \($0)" } ?? "\(verb) on one of your devices"
        case .ownerKey?, .localPresence?, .localPassphrase?: "\(verb) at a terminal"
        case .orchestrator?: "\(verb) by your orchestrator"
        case .quote?: "\(verb) by your orchestrator, quoting you"
        case .policy?: "\(verb) by your policy"
        case .requester?: "\(verb) by the agent"
        case .system?: "\(verb) by cylinder"
        case let other?: "\(verb) by \(other.rawValue)"
        case nil: nil
        }
    }

    /// How many grants there are and who gave them. What the orchestrator approved is not the owner's.
    static func holdings(_ approved: [GrantModel], automatic: Int) -> String {
        func count(_ giver: GrantModel.Giver) -> Int { approved.filter { $0.giver == giver }.count }
        let (yours, orchestrators, others) = (count(.owner), count(.orchestrator), count(.other))
        var parts = yours > 0 || approved.isEmpty ? ["\(yours) you approved"] : []
        if orchestrators > 0 { parts.append("\(orchestrators) your orchestrator approved") }
        if others > 0 { parts.append("\(others) approved otherwise") }
        if automatic > 0 || approved.isEmpty { parts.append("\(automatic) automatic") }
        return parts.joined(separator: " · ")
    }

    static func earlier(_ resolution: ResolutionModel) -> String {
        let result =
            switch resolution.state {
            case .approved: decided("Approved", by: resolution.decidedBy, device: resolution.deviceName) ?? "Approved"
            case .denied: decided("Denied", by: resolution.decidedBy, device: resolution.deviceName) ?? "Denied"
            case .expired: "Ran out. Nothing was granted."
            case .withdrawn: "The agent gave up. Nothing was granted."
            default: resolution.state.rawValue
            }
        return resolution.note.map { "\(result): “\($0)”" } ?? result
    }

    static func platform(_ platform: DevicePlatform) -> String {
        platform == .ios ? "iPhone" : platform == .macos ? "Mac" : platform.rawValue
    }

    static func presence(_ presence: DevicePresence, on platform: DevicePlatform) -> String {
        switch presence {
        case .biometry: platform == .ios ? "Face ID or Touch ID" : "Touch ID"
        case .passcode: platform == .ios ? "Passcode" : "Password"
        case .absent: "Nothing (a test build)"
        default: presence.rawValue
        }
    }

    static func tiers(_ tiers: [Tier]) -> String {
        tiers.contains(.strong)
            ? "Everything, strong requests too" : tiers.contains(.word) ? "Everything but strong requests" : "Nothing"
    }

    static func boxKind(_ kind: String) -> String {
        switch kind {
        case "macos": "Mac"
        case "linux": "Linux"
        default: kind
        }
    }

    /// A name as one word of a command to copy, whatever it holds.
    static func shellWord(_ name: String) -> String {
        let isPlain = !name.isEmpty && !name.hasPrefix("-")
            && name.unicodeScalars.allSatisfy { $0.isASCII && ($0.properties.isAlphabetic || "0123456789-_.".unicodeScalars.contains($0)) }
        return isPlain ? name : "'" + name.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    // MARK: Who asks

    /// What the box saw, in the box's name.
    static func observed(_ requester: RequesterModel, on box: String) -> String {
        var parts: [String] = []
        if let seen = requester.observed {
            let user = seen.user.map { "user \($0)" } ?? seen.uid.map { "user \($0)" } ?? "a user without a name"
            let how: String =
                switch seen.via {
                case "lease"?: ", known by its lease"
                case "orchestrator"?: ", your orchestrator"
                case "env"?: ", by its own word only"
                case let via?: ", \(via)"
                case nil: ""
                }
            parts.append("\(box) saw: \(user)\(how)")
        } else {
            parts.append("\(box) could not see who asks")
        }
        if let parent = requester.parentGrant { parts.append("already holds \(parent)") }
        return parts.joined(separator: " · ")
    }

    static func advisory(_ box: String) -> String { "Agents on \(box) could act without this approval." }

    // MARK: Connection

    static func problem(_ problem: HubProblem, now: Date) -> Message {
        switch problem {
        case .tailnetOff:
            Message(
                look: .caution, symbol: "network.slash", title: "Tailscale is off",
                lines: ["Open the Tailscale app on this device and connect. Then try again."])
        case .hubMachineSilent:
            Message(
                look: .caution, symbol: "moon.zzz", title: "Your Mac does not answer",
                lines: [
                    "It is asleep, offline or off the tailnet. This device cannot tell which.",
                    "Requests wait there. Nothing is approved without you.",
                ])
        case .hubNotRunning:
            Message(
                look: .caution, symbol: "power", title: "The hub is not running",
                lines: ["Your Mac answers, but the hub on it does not. Start it on the Mac:"], command: "cy-hub serve")
        case .clockWrong(let device, let hub):
            Message(
                look: .caution, symbol: "clock.badge.exclamationmark", title: "The clocks do not match",
                lines: [
                    "This device says \(moment(device.date, now: now)), "
                        + (hub.map { "the hub says \(moment($0.date, now: now))." } ?? "the hub says something else."),
                    "Set the wrong one right, then try again.",
                ])
        case .appTooOld:
            Message(
                look: .caution, symbol: "arrow.down.app", title: "Update this app",
                lines: ["Your hub is newer than this app and no longer understands it. Nothing can be decided here."])
        case .deviceRevoked:
            Message(
                look: .danger, symbol: "iphone.slash", title: "Your hub says this device was removed",
                lines: [
                    "Did you remove it on your Mac? Then forget the pairing here.",
                    "If not, look again. Nothing was deleted.",
                ])
        case .other(let text):
            Message(look: .caution, symbol: "exclamationmark.circle", title: "The hub cannot be used now", lines: [text])
        }
    }

    /// On the Mac, whose hub answers here: so never "the hub is not running" or "your Mac does not answer".
    static func phoneCannotReach(_ problem: HubProblem, now: Date) -> Message {
        var message = Message(
            look: .caution, symbol: "iphone.slash", title: "Your phone cannot reach this Mac")
        switch problem {
        case .tailnetOff:
            message.lines = ["Tailscale is off on this Mac. Open the Tailscale app and connect."]
        case .hubMachineSilent, .hubNotRunning, .other:
            message.lines = ["The hub runs, but nothing answers at its Tailscale address. See what Tailscale passes on:"]
            message.command = "tailscale serve status"
        case .clockWrong, .appTooOld, .deviceRevoked:
            message.lines = ["The hub runs, but its Tailscale address answers: \(Self.problem(problem, now: now).title)."]
        }
        return message
    }

    static func age(_ asOf: Date?, now: Date) -> String {
        asOf.map { "What you see is from \(ago($0, now: now))." } ?? "Nothing was loaded yet."
    }

    /// Under the title: which boxes talk to the hub.
    static func boxes(_ boxes: [BoxModel], now: Date, isShort: Bool = false) -> (text: String, isGood: Bool) {
        guard !boxes.isEmpty else { return ("Connected", true) }
        let silent = boxes.filter { !$0.isFresh }
        if isShort {
            return silent.isEmpty
                ? ("hub running · \(count(boxes.count, "box", "boxes"))", true)
                : ("\(silent.count == 1 ? silent[0].id : "\(silent.count) boxes") silent", false)
        }
        guard silent.isEmpty else {
            let names = silent.map(\.id)
            let seen = silent.count == 1 ? silent[0].lastSeenAt.map { ", last seen \(ago($0, now: now))" } ?? "" : ""
            return ("\(names.count > 2 ? "\(names.count) boxes are" : list(names) + (names.count == 1 ? " is" : " are")) silent\(seen)", false)
        }
        return ("\(boxes.count > 3 ? "\(boxes.count) boxes" : list(boxes.map(\.id))) connected · just now", true)
    }

    // MARK: A request

    static func failure(_ failure: VerificationFailure?) -> String {
        switch failure {
        case .unreadable?: "Its content cannot be read, or holds hidden characters."
        case .unknownBox(let box)?: "It names the box “\(AgentText(box))”, which you never added."
        case .wrongKey(let box)?: "It is not signed with the key of \(AgentText(box))."
        case .badSignature?: "Its signature does not match its content."
        case .otherRequest?: "The signed content is another request than the one listed."
        case nil: "It could not be checked."
        }
    }

    static func notVerified(_ failure: VerificationFailure?) -> Message {
        Message(
            look: .danger, symbol: "xmark.shield.fill", title: "Not verified",
            lines: [
                Self.failure(failure),
                "So its content is not shown here, and it can only be denied.",
            ])
    }

    static let updateToDecide = Message(
        look: .caution, symbol: "arrow.down.app", title: "Update the app to decide this",
        lines: ["This app does not know this kind of request. You can deny it."])

    static func elsewhere(_ devices: [String]) -> Message {
        Message(
            look: .neutral, symbol: "lock", title: "Not on this device",
            lines: [
                devices.isEmpty
                    ? "None of your devices may decide this request. Decide it in a terminal on your Mac."
                    : "This device may not decide this request. Decide it on \(list(devices, "or"))."
            ])
    }

    static func refusedBefore(_ refusal: BoxRefusal, box: String) -> Message {
        Message(
            look: .caution, symbol: "exclamationmark.arrow.circlepath", title: "\(box) did not take the last answer",
            lines: [refusal.message, "You can decide again."])
    }

    /// What a dangerous request is called. "Strong" only where the owner alone decides; one that is
    /// dangerous for its access may still be one an orchestrator can answer.
    static func dangerName(_ tier: Tier?) -> String { tier == .word ? "High-risk" : "Strong" }

    /// Who may answer.
    static func whoAnswers(_ tier: Tier) -> String {
        tier == .word
            ? "Your orchestrator may answer this too. The first answer counts." : "Only you can answer this."
    }

    /// The danger band's second line.
    static func danger(_ content: RequestContent) -> String {
        ([content.highestAccess.map { "\($0) access" } ?? content.title] + content.labels.map { "labelled \($0)" })
            .joined(separator: " · ")
    }

    /// cylinder's one line about a request.
    static func facts(_ content: RequestContent) -> String {
        ([content.highestAccess?.rawValue, content.target].compactMap { $0 } + content.labels.map { "labelled \($0)" })
            .joined(separator: " · ")
    }

    /// How a request ended, or where its answer is. `nil` while it can be decided.
    static func outcome(_ phase: DecisionPhase, box: String, now: Date) -> Message? {
        let nothing = "Nothing was granted."
        switch phase {
        case .loading, .open, .working: return nil
        case .notDelivered(let verdict, let problem):
            let why = Self.problem(problem, now: now)
            return Message(
                look: .caution, symbol: "paperplane", title: "Your answer did not arrive",
                lines: [
                    "\(verdict == .approve ? "The approval" : "The denial") is signed but not delivered. \(why.title).",
                    "“Send again” sends the same answer. It does not ask you again.",
                ])
        case .decidedHere(let receipt):
            let reach = receipt.scope == .once ? " for one run" : receipt.scope == .job ? " until the job ends" : ""
            let part = receipt.refused.isEmpty ? "" : " in part"
            let refused = receipt.refused.map { "Refused: \($0.text)." }
            return receipt.decision == .approve
                ? Message(
                    look: .good, symbol: "checkmark.circle.fill", title: "Approved\(part)\(reach)",
                    lines: ["\(box) confirmed it \(atMoment(receipt.at, now: now))."] + refused)
                : Message(
                    look: .neutral, symbol: "xmark.circle.fill", title: "Denied",
                    lines: ["\(box) confirmed it \(atMoment(receipt.at, now: now)). \(nothing)"])
        case .waitingForBox(let receipt, let seen):
            return Message(
                look: .neutral, symbol: "hourglass", title: "Sent, waiting for \(box)",
                lines: [
                    "Your \(receipt.decision == .approve ? "approval" : "denial") counts when \(box) picks it up.",
                    seen.map { "It last checked in \(ago($0, now: now))." } ?? "It has not checked in yet.",
                ])
        case .decidedElsewhere(let resolution, let dropped):
            let verb = resolution.decision == .deny ? "Denied" : "Approved"
            let sent = dropped ? "Your answer came later and did not count." : "Nothing was sent from this device."
            let symbol = resolution.decision == .deny ? "xmark.circle" : "checkmark.circle"
            if resolution.decidedBy == .orchestrator {
                let at = atMoment(resolution.at, now: now)
                return Message(
                    look: .neutral, symbol: symbol, title: "Your orchestrator \(verb.lowercased()) this",
                    lines: ["It did so \(at), in its own name. \(sent)"])
            }
            var lines = [
                (decided(verb, by: resolution.decidedBy, device: resolution.deviceName) ?? verb) + " "
                    + atMoment(resolution.at, now: now) + "."
            ]
            if let note = resolution.note { lines.append("Note: “\(note)”") }
            lines.append(sent)
            return Message(look: .neutral, symbol: symbol, title: "Already decided", lines: lines)
        case .refusedByBox(let refusal):
            return Message(
                look: .danger, symbol: "xmark.octagon", title: "\(box) refused your answer",
                lines: [refusal.message, "The request is over. \(nothing)"])
        case .expired:
            return Message(
                look: .neutral, symbol: "clock.badge.xmark", title: "The time ran out",
                lines: ["\(nothing) The agent has to ask again."])
        case .withdrawn:
            return Message(
                look: .neutral, symbol: "arrow.uturn.backward.circle", title: "The agent gave up",
                lines: ["It does not wait for an answer any more. \(nothing)"])
        case .notFound:
            return Message(
                look: .neutral, symbol: "questionmark.circle", title: "This request is gone",
                lines: ["Your hub does not know it any more."])
        case .unavailable(let problem): return Self.problem(problem, now: now)
        }
    }

    static func notice(_ notice: DecisionNotice) -> Message {
        switch notice {
        case .changed:
            Message(
                look: .caution, symbol: "arrow.triangle.2.circlepath", title: "The request changed",
                lines: ["This is the new one. Read it from the start; nothing was sent."])
        case .presenceCancelled:
            Message(look: .neutral, symbol: "hand.raised", title: "Not approved", lines: ["You stopped it. Nothing was sent."])
        case .presenceFailed:
            Message(
                look: .caution, symbol: "exclamationmark.lock", title: "Not approved",
                lines: ["This device did not recognise you. Nothing was sent."])
        case .biometryChanged:
            Message(
                look: .caution, symbol: "person.badge.key", title: "Pair again to approve",
                lines: ["The faces or fingers on this device changed, so its key is gone. You can still read and deny."])
        case .refused(let refusal):
            Message(
                look: .caution, symbol: "exclamationmark.circle", title: "The hub did not take the answer",
                lines: [AgentText(refusal.message).description])
        }
    }

    // MARK: Ending a grant

    static func ending(_ ending: GrantEnding, box: String, now: Date) -> Message {
        switch ending {
        case .sending: Message(look: .neutral, symbol: "paperplane", title: "Ending…")
        case .waitingForBox(let seen):
            Message(
                look: .neutral, symbol: "hourglass", title: "Ends when \(box) checks in",
                lines: [seen.map { "It last did \(ago($0, now: now))." } ?? "It has not checked in yet."])
        case .ended: Message(look: .good, symbol: "checkmark.circle.fill", title: "Ended")
        case .alreadyEnded: Message(look: .neutral, symbol: "checkmark.circle", title: "It had already ended")
        case .refused(let reason):
            Message(
                look: .danger, symbol: "xmark.octagon", title: "\(box) refused to end it",
                lines: [reason, "The access is still active."])
        case .expired:
            Message(
                look: .caution, symbol: "clock.badge.xmark", title: "Not ended",
                lines: ["\(box) did not check in for a day. The access is still active."])
        case .failed(let problem):
            Message(
                look: .caution, symbol: "exclamationmark.circle", title: "Not ended",
                lines: ["\(Self.problem(problem, now: now).title). The access is still active."])
        }
    }

    // MARK: Pairing

    static func unpaired(_ reason: UnpairedReason) -> Message? {
        switch reason {
        case .fresh: nil
        case .removedByOwner:
            Message(
                look: .neutral, symbol: "iphone.slash", title: "This device was removed",
                lines: ["Its keys are deleted. Pair it again to use it."])
        case .keysUnreadable:
            Message(
                look: .neutral, symbol: "key.slash", title: "The old pairing cannot be read",
                lines: ["That happens after a restore, or with a build from another team. Pair again, under the same name if you like."])
        case .unpairedHere:
            Message(
                look: .good, symbol: "checkmark.circle.fill", title: "Unpaired", lines: ["The keys on this device are deleted."])
        case .unpairedHereOnly(let command):
            Message(
                look: .caution, symbol: "exclamationmark.circle", title: "Unpaired on this device only",
                lines: ["The hub did not answer, so your Mac still lists this device. Remove it there:"], command: command)
        }
    }

    static func pairing(_ failure: PairingFailure, now: Date) -> Message {
        func failed(_ symbol: String, _ title: String, _ lines: String..., look: Message.Look = .caution) -> Message {
            Message(look: look, symbol: symbol, title: title, lines: lines)
        }
        switch failure {
        case .badLink:
            return failed("link", "This is not a pairing link", "Copy the whole link, or scan the code on your Mac.")
        case .addressNotAllowed(let address):
            return failed("network.slash", "This address is not allowed", "The link names \(AgentText(address)). Nothing was sent there.")
        case .offerExpired: return failed("clock.badge.xmark", "The code ran out", "Start the pairing again on your Mac.")
        case .offerUsed:
            return failed(
                "person.2.slash", "Another device used this code", "If that was not you, say no on your Mac. Then start again.",
                look: .danger)
        case .noPresence:
            return failed(
                "lock.open", "This device has no lock", "Approving needs Face ID, Touch ID or a passcode. Set one up, then pair.")
        case .presenceCancelled: return failed("hand.raised", "Stopped", "You stopped it. No key was kept.", look: .neutral)
        case .rejected: return failed("hand.raised", "Your Mac said no", "The new keys are deleted.")
        case .ownerMismatch:
            return failed(
                "exclamationmark.shield", "This was not your Mac",
                "The key that came back is not the one in the code. Nothing was trusted, and the new keys are deleted.", look: .danger)
        case .hub(let problem): return Self.problem(problem, now: now)
        case .keys(let error):
            return error.isLocked
                ? failed("lock", "Unlock this device", "Its key store is locked. Unlock it and try again.")
                : failed("key.slash", "No key could be made", "This device could not make or keep its keys.")
        }
    }

    static func deviceNotice(_ notice: DeviceNotice) -> Message {
        let kind = platform(notice.platform)
        return notice.change == .added
            ? Message(
                look: .caution, symbol: "iphone.badge.checkmark", title: "New approver device: \(notice.deviceName)",
                lines: ["This \(kind) can now approve requests. If you did not pair it, remove it on your Mac at once."])
            : Message(
                look: .neutral, symbol: "iphone.slash", title: "Approver device removed: \(notice.deviceName)",
                lines: ["This \(kind) can no longer approve requests."])
    }
}

extension Access {
    fileprivate var rank: Int {
        switch self {
        case .read: 1
        case .write: 2
        case .admin: 3
        // Not known here, so it counts as the most.
        default: 4
        }
    }

    var symbol: String {
        switch self {
        case .read: "eye"
        case .write: "pencil"
        default: "gearshape.2.fill"
        }
    }
}

extension RequestContent {
    /// The widest access any capability gives.
    var highestAccess: Access? { capabilities.map(\.access).max { $0.rank < $1.rank } }

    /// The owner's labels, each once, in their order.
    var labels: [String] {
        capabilities.flatMap(\.labels).reduce(into: []) { if !$0.contains($1) { $0.append($1) } }
    }

    /// The repositories, or cylinder's title when there are none.
    var target: String {
        guard let repos = grant?.repos, let first = repos.first else { return title }
        return repos.count > 2 ? "\(first) and \(repos.count - 1) more" : Wording.list(repos)
    }
}

extension GrantModel {
    enum Giver { case owner, orchestrator, other }

    /// Who approved it. Only what names the owner counts as the owner's; an orchestrator that quotes the
    /// owner, in older records, is still the orchestrator.
    var giver: Giver {
        switch decidedBy {
        case .device?, .ownerKey?, .localPresence?, .localPassphrase?: .owner
        case .orchestrator?, .quote?: .orchestrator
        default: .other
        }
    }

    /// The capability that matters most first.
    var sortedCapabilities: [RequestedCapability] {
        capabilities.enumerated().sorted {
            ($1.element.verdict == .strong ? 1 : 0, $1.element.access.rank, $0.offset)
                < ($0.element.verdict == .strong ? 1 : 0, $0.element.access.rank, $1.offset)
        }.map(\.element)
    }

    /// The weightiest thing it allows, in cylinder's plain words.
    var headline: String {
        guard let first = sortedCapabilities.first else { return title }
        // Without words for it, cylinder repeats the string; its title reads better.
        return first.text == first.capability ? title : first.text
    }

    /// When it ends if nobody uses it, or at the latest.
    var endsAt: Date? { [idleExpiresAt, maxExpiresAt].compactMap { $0 }.min() }
}

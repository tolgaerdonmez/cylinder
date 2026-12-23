#if os(macOS)
// The rest of the app: who has access, what was answered, everything that happened, the machines, and adding a
// phone. Each is a page over the list, with the way back on top.
import ApprovalProtocol
import ApproverCore
import CoreImage.CIFilterBuiltins
import SwiftUI

extension Inbox.Place {
    var title: String {
        switch self {
        case .access: "Access now"
        case .grant: "Access"
        case .automatic: "Automatic"
        case .earlier: "Earlier"
        case .happened: "Everything that happened"
        case .machines: "Machines and phones"
        case .addDevice: "Add a phone"
        }
    }

    /// Under a list that nobody signed.
    var isReport: Bool {
        switch self {
        case .access, .grant, .automatic, .happened: true
        case .earlier, .machines, .addDevice: false
        }
    }
}

struct PlacePage: View {
    let inbox: Inbox
    let place: Inbox.Place

    private var session: any SessionProviding { inbox.session }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PageTop(inbox: inbox)
            HStack(spacing: Space.s) {
                Text(verbatim: place.title).font(Letters.title).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                if place == .earlier {
                    Button("Everything that happened") { inbox.go(to: .happened) }
                        .font(Letters.smallStrong).buttonStyle(Quiet(hasField: true))
                }
            }
            .padding(.leading, Size.page).padding(.trailing, Space.l).padding(.bottom, Space.s)
            if place == .addDevice {
                if let admin = inbox.admin { AddDevice(inbox: inbox, admin: admin) }
            } else {
                Capped(most: Size.request(in: inbox.room) - Size.head * 1.9) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            if case .unavailable = session.connection { age }
                            content
                            if place.isReport {
                                Text(ReportNote.text).font(Letters.small).foregroundStyle(Ink.quiet).whole()
                                    .padding(.horizontal, Size.page).padding(.vertical, Space.m)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .modifier(Fades())
                }
                .padding(.bottom, Space.l)
            }
        }
    }

    /// What is wrong stands in the list; here only how old this is.
    private var age: some View {
        Live { now in
            Text(verbatim: "Not connected. \(Wording.age(session.pending.state.asOf, now: now))").font(Letters.small).foregroundStyle(Ink.care).whole()
        }
        .padding(.horizontal, Size.page).padding(.bottom, Space.s)
    }

    @ViewBuilder private var content: some View {
        switch place {
        case .access: AccessLines(inbox: inbox)
        case .grant(let grant): shared { GrantDetails(session: session, reference: grant) }
        case .automatic: shared { AutomaticList(session: session) { inbox.go(to: .grant($0)) } }
        case .earlier: EarlierLines(inbox: inbox)
        case .happened:
            shared {
                VStack(alignment: .leading, spacing: Space.s) {
                    ActivityList(session: session) { inbox.open($0) }
                    if session.roster.boxes.count > 1 {
                        MachineFilter(session: session).font(Letters.small).menuStyle(.button).buttonStyle(Quiet()).fixedSize()
                            .foregroundStyle(Ink.quiet)
                    }
                }
            }
        case .machines:
            shared { MachineList(session: session, admin: inbox.admin) }
            if let admin = inbox.admin {
                Button("Add a phone") {
                    inbox.go(to: .addDevice)
                    Task { await admin.addDevice() }
                }
                .buttonStyle(AnswerStyle(side: .left)).padding(.horizontal, Size.page).padding(.vertical, Space.m)
            }
        case .addDevice: EmptyView()
        }
    }

    /// What both apps show has a margin of its own.
    private func shared(@ViewBuilder _ content: () -> some View) -> some View {
        content().padding(.horizontal, Size.page - Space.l)
    }
}

// MARK: - Who has access

private struct AccessLines: View {
    let inbox: Inbox

    var body: some View {
        let grants = inbox.session.grants
        let asked = grants.grants.filter { $0.tier != .auto }
        ForEach(inbox.underWay) { card in
            Live { now in
                if let message = Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: now) {
                    VStack(alignment: .leading, spacing: Space.xs) {
                        Text(verbatim: Words.line(card.drawn).what).font(Letters.plain).unhyphenated()
                        Text(verbatim: ([message.title + "."] + message.lines).joined(separator: " ")).font(Letters.small).foregroundStyle(Ink.quiet)
                    }
                    .whole()
                }
            }
            .modifier(PlaceLine())
        }
        if asked.isEmpty {
            Text(grants.state.asOf == nil ? "Asking your hub…" : "Nobody has access that was approved.")
                .font(Letters.plain).foregroundStyle(Ink.quiet).modifier(PlaceLine())
        }
        ForEach(GrantModel.underTheirParents(asked), id: \.grant.id) { grant, _ in AccessLine(inbox: inbox, grant: grant) }
        if grants.counts.auto > 0 {
            Button { inbox.go(to: .automatic) } label: {
                HStack(spacing: Space.s) {
                    Text(verbatim: "\(grants.counts.auto) automatic, by your rules")
                    Image(systemName: "chevron.right").accessibilityHidden(true)
                }
                .font(Letters.small).foregroundStyle(Ink.quiet)
            }
            .buttonStyle(Quiet()).padding(.horizontal, Size.page - Space.m)
        }
    }
}

private struct PlaceLine: ViewModifier {
    func body(content: Content) -> some View {
        content.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, Size.page).padding(.vertical, Space.m)
    }
}

/// What it may do, who and for how long, and the way to end it.
private struct AccessLine: View {
    let inbox: Inbox
    let grant: GrantModel

    var body: some View {
        HStack(alignment: .top, spacing: Space.l) {
            Button { inbox.go(to: .grant(grant.id)) } label: {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: Words.line(grant.capabilities, or: grant.title)).font(Letters.plain).unhyphenated()
                    Live { now in
                        VStack(alignment: .leading, spacing: Space.xs) {
                            Text(verbatim: second(now)).foregroundStyle(Ink.quiet)
                            if !grant.refused.isEmpty {
                                Text(verbatim: "Refused: \(Wording.list(grant.refused.map(\.text)))").foregroundStyle(Ink.quiet).unhyphenated()
                            }
                            if let ending = grant.ending {
                                let message = Wording.ending(ending, box: grant.id.box, now: now)
                                Text(verbatim: ([message.title + (message.lines.isEmpty ? "" : ".")] + message.lines).joined(separator: " "))
                                    .foregroundStyle(message.look == .good || message.look == .neutral ? Ink.quiet : Ink.care)
                            }
                        }
                        .font(Letters.small)
                    }
                }
                .multilineTextAlignment(.leading).whole().frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityHint("Opens it")
            if grant.canEnd { EndButton(session: inbox.session, grant: grant) }
        }
        .modifier(PlaceLine())
    }

    private func second(_ now: Date) -> String {
        // His own yes needs no words here. Somebody else's is never taken for his.
        let other = [.orchestrator, .quote].contains(grant.decidedBy) ? ", approved by your orchestrator" : ""
        return "\(grant.claimedJob.quoted) on \(grant.id.box)" + (grant.endsAt.map { ", \(Wording.timeLeft(until: $0, now: now))" } ?? "") + other
    }
}

// MARK: - Earlier

private struct EarlierLines: View {
    let inbox: Inbox

    var body: some View {
        let earlier = inbox.session.pending.earlier
        if earlier.isEmpty { Text("No request is over yet.").font(Letters.plain).foregroundStyle(Ink.quiet).modifier(PlaceLine()) }
        ForEach(earlier) { EarlierLine(request: $0) }
    }
}

/// What was asked and how it ended. A click shows what the agent said, in its place.
private struct EarlierLine: View {
    let request: EarlierRequestModel
    @State private var isOpen = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(isStill ? nil : Motion.animation) { isOpen.toggle() } } label: {
                VStack(alignment: .leading, spacing: Space.xs) {
                    // Only from bytes that verify. Else cylinder's title, and nothing an agent wrote.
                    Text(verbatim: Words.line(request.content?.capabilities ?? [], or: request.title)).font(Letters.plain).unhyphenated()
                    Live(every: 60) { now in
                        Text(verbatim: "\(Wording.moment(request.resolution.at, now: now)): \(Wording.earlier(request.resolution))")
                            .font(Letters.small).foregroundStyle(Ink.quiet)
                    }
                }
                .multilineTextAlignment(.leading).whole()
            }
            .buttonStyle(LineField()).accessibilityValue(isOpen ? "open" : "closed")
            if isOpen {
                VStack(alignment: .leading, spacing: Space.m) {
                    if let content = request.content { Speech(content) }
                    if let reason = request.resolution.orchestratorReason {
                        Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.")
                    }
                    Text(verbatim: "On \(request.box). \(request.title)").font(Letters.small).foregroundStyle(Ink.quiet).unhyphenated().whole()
                }
                .padding(.horizontal, Size.page).padding(.vertical, Space.s)
            }
        }
    }
}

// MARK: - Adding and removing a device

/// It runs `cy device pair`; the question for the owner's key is `cy`'s own. What can be done stands where the
/// two answers of a request stand.
private struct AddDevice: View {
    let inbox: Inbox
    let admin: any DeviceAdminProviding

    var body: some View {
        VStack(alignment: .leading, spacing: Space.l) {
            content.whole()
            Spacer(minLength: 0)
            // Where `cy` normally is, it says nothing. From elsewhere it is worth a look, in full.
            if let path = admin.cyPath, !DeviceAdmins.isUsualPlace(path) {
                Text(verbatim: "Runs \(path)").font(Letters.small).foregroundStyle(Ink.quiet).unhyphenated().whole()
            }
            HStack(spacing: 0) {
                switch admin.phase {
                case .idle, .starting, .offer, .removing: Button("Cancel") { inbox.back() }.buttonStyle(AnswerStyle(side: .left))
                case .claimed: Button("Do not add it") { inbox.back() }.buttonStyle(AnswerStyle(side: .left))
                default: EmptyView()
                }
                Spacer(minLength: Size.page)
                switch admin.phase {
                case .rejected, .expired, .failed:
                    AsyncButton("Start again") { await admin.addDevice() }.buttonStyle(AnswerStyle(side: .right))
                case .confirmed, .unavailable, .removed: Button("Done") { inbox.back() }.buttonStyle(AnswerStyle(side: .right))
                default: EmptyView()
                }
            }
            .frame(height: Size.answer)
        }
        .padding(.horizontal, Size.page).padding(.bottom, Size.page)
        .frame(height: Size.request(in: inbox.room) - Size.head * 1.55)
    }

    @ViewBuilder private var content: some View {
        switch admin.phase {
        case .idle, .starting, .removing, .removed: Text("Starting…").font(Letters.plain).foregroundStyle(Ink.quiet)
        case .unavailable(let command):
            Text("The program cy was not found on this Mac. Run this in a terminal instead:").font(Letters.plain)
            Text(verbatim: command).font(Letters.exact).unhyphenated().textSelection(.enabled)
        case .offer(let link, let expiresAt):
            QRCode(text: link).frame(width: 200, height: 200)
            VStack(alignment: .leading, spacing: Space.xs) {
                Text("Open Cylinder Approver on the phone and scan this.").font(Letters.strong)
                Text("It can then answer your agents' requests, strong ones too. You need your owner key for the next step.")
                    .font(Letters.small).foregroundStyle(Ink.quiet)
            }
            HStack(spacing: Space.xs) {
                CopyButton(text: link).buttonStyle(Quiet()).padding(.leading, -Space.m)
                Live(every: 1) { now in Text(verbatim: Wording.timeLeft(until: expiresAt, now: now)).monospacedDigit() }
            }
            .font(Letters.small).foregroundStyle(Ink.quiet)
        case .claimed(let name, let platform, let presence, let replaces):
            Text(verbatim: "“\(name)” wants to join").font(Letters.strong)
            Text("Look at the phone. cy asks up to three times; confirm only the words you see there, cancel the others.")
                .font(Letters.title)
            Text("Some of the words are wrong on purpose. If none of them are on the phone, cancel all: then somebody else opened your code.")
                .font(Letters.plain).foregroundStyle(Ink.quiet)
            Text(verbatim: "\(Wording.platform(platform)), approves with \(Wording.presence(presence, on: platform))")
                .font(Letters.small).foregroundStyle(Ink.quiet)
            if replaces != nil {
                Text(verbatim: "It takes the place of the device “\(name)” you have now.").font(Letters.small).foregroundStyle(Ink.care)
            }
        case .confirmed, .rejected, .expired, .failed:
            if let message = DeviceResult.adding(admin.phase) {
                Text(verbatim: message.title).font(Letters.strong)
                ForEach(message.lines, id: \.self) { Text(verbatim: $0).font(Letters.plain).foregroundStyle(Ink.quiet) }
            }
        }
    }
}

enum DeviceResult {
    static func adding(_ phase: DeviceAdminPhase) -> Message? {
        switch phase {
        case .confirmed: Message(look: .good, symbol: "checkmark.circle.fill", title: "The phone is paired")
        case .rejected(let reason):
            Message(
                look: .neutral, symbol: "hand.raised", title: "Not paired",
                lines: [
                    reason == "declined"
                        ? "You cancelled, or confirmed words that are not the device's. Nothing was added."
                        : "The new device did not pass the check (\(reason)). It cannot approve anything."
                ])
        case .expired: Message(look: .neutral, symbol: "clock.badge.xmark", title: "The code ran out", lines: ["No device was added."])
        case .failed(let text): Message(look: .caution, symbol: "exclamationmark.circle", title: "That did not work", lines: [text])
        default: nil
        }
    }

    static func removing(_ phase: DeviceAdminPhase, name: String) -> Message? {
        switch phase {
        case .removing(name): Message(look: .neutral, symbol: "hourglass", title: "Waiting for your owner key…")
        case .removed(name): Message(look: .good, symbol: "checkmark.circle.fill", title: "Removed")
        case .unavailable(let command):
            Message(
                look: .caution, symbol: "terminal", title: "Run this in a terminal",
                lines: ["The program cy was not found on this Mac."], command: command)
        case .rejected, .failed: adding(phase)
        default: nil
        }
    }
}

/// Two clicks in the same place, as with ending an access. `cy` then asks for the owner's key.
struct RemoveDevice: View {
    let admin: any DeviceAdminProviding
    let name: String
    @State private var askedAt: Date?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Button(askedAt == nil ? "Remove" : "Remove now?") {
                if let askedAt {
                    guard askedAt.timeIntervalSinceNow < -0.4 else { return }
                    self.askedAt = nil
                    Task { await admin.removeDevice(named: name) }
                } else {
                    let now = Date.now
                    askedAt = now
                    Task {
                        try? await Task.sleep(for: .seconds(4))
                        if askedAt == now { askedAt = nil }
                    }
                }
            }
            .font(Letters.smallStrong).buttonStyle(Quiet(hasField: true))
            if let message = DeviceResult.removing(admin.phase, name: name) {
                Text(verbatim: ([message.title] + message.lines).joined(separator: ". ")).font(Letters.small).foregroundStyle(Ink.quiet)
                if let command = message.command { Text(verbatim: command).font(Letters.exact).unhyphenated().textSelection(.enabled) }
            }
        }
        .whole().padding(.vertical, Space.s)
    }
}

/// Black on white in every appearance, or a camera may not read it.
struct QRCode: View {
    let text: String

    private var image: CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        return CIContext().createCGImage(output, from: output.extent)
    }

    var body: some View {
        if let image {
            Image(decorative: image, scale: 1).interpolation(.none).resizable().scaledToFit()
                .padding(12).background(Color.white, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityElement().accessibilityLabel("QR code for the new device")
        }
    }
}

struct CopyButton: View {
    let text: String
    @State private var isCopied = false

    var body: some View {
        Button(isCopied ? "Copied" : "Copy the link") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
            isCopied = true
        }
    }
}
#endif

import ApprovalProtocol
import ApproverCore
import SwiftUI

/// One request, opened. The only screen with approve.
///
/// On the iPhone it is a page of a navigation stack. In the Mac panel it is the panel's content, two
/// columns wide (`PanelView` shows it).
public struct RequestView: View {
    private let session: any SessionProviding
    private let requestID: String
    private let isVisible: Bool
    private let openGrant: ((GrantRef) -> Void)?
    private let close: (() -> Void)?
    @State private var decision: (any DecisionProviding)?

    /// - Parameters:
    ///   - isVisible: `false` while the view exists but nobody sees it, as in a closed panel. Approve
    ///     is off then. A presence prompt that is up counts as visible.
    ///   - openGrant: where "Show the access" after an approval leads. `nil`: no such button.
    ///   - close: for "Done". `nil`: dismisses, which goes back in a navigation stack.
    public init(
        session: any SessionProviding, requestID: String, isVisible: Bool = true,
        openGrant: ((GrantRef) -> Void)? = nil, close: (() -> Void)? = nil
    ) {
        self.session = session
        self.requestID = requestID
        self.isVisible = isVisible
        self.openGrant = openGrant
        self.close = close
    }

    public var body: some View {
        ZStack {
            if let decision, decision.requestID == requestID {
                RequestPage(
                    session: session, decision: decision, isVisible: isVisible, openGrant: openGrant, close: close
                )
                .id(requestID)
            } else {
                ProgressView().frame(maxWidth: .infinity, minHeight: 200)
            }
        }
        .onChange(of: requestID, initial: true) { decision = session.decision(for: requestID) }
    }
}

struct RequestPage: View {
    let session: any SessionProviding
    let decision: any DecisionProviding
    let isVisible: Bool
    let openGrant: ((GrantRef) -> Void)?
    let close: (() -> Void)?

    @State private var note = ""
    @State private var lifetime: Duration?
    @State private var showsSigned = false
    @State private var scroll = ScrollPosition(edge: .top)
    @Environment(\.dismiss) private var dismiss
    @Environment(\.approverClock) private var clock
    @Environment(\.panelHeight) private var panelHeight
    @Environment(\.dynamicTypeSize) private var typeSize

    private var plan: RequestPlan { RequestPlan(decision.request, decision.phase) }

    var body: some View {
        page
            .onAppear { decision.setOnScreen(isVisible) }
            .onDisappear { decision.setOnScreen(false) }
            .onChange(of: isVisible) { decision.setOnScreen(isVisible) }
            .onChange(of: decision.revision) {
                note = ""
                lifetime = nil
                showsSigned = false
                scroll.scrollTo(edge: .top)
            }
            // One run has its own end: a time picked before must not go along unseen.
            .onChange(of: decision.scope) { lifetime = nil }
            .onChange(of: decision.phase) {
                guard let outcome = Wording.outcome(decision.phase, box: box, now: clock.now()) else { return }
                scroll.scrollTo(edge: .top)
                AccessibilityNotification.Announcement(outcome.title).post()
            }
            .onChange(of: decision.notice) {
                if let notice = decision.notice {
                    if typeSize.isAccessibilitySize { scroll.scrollTo(edge: .top) }
                    AccessibilityNotification.Announcement(Wording.notice(notice).title).post()
                }
            }
            .calmChange(of: decision.phase)
            .calmChange(of: decision.notice)
            .sheet(isPresented: $showsSigned) {
                if let request = decision.request { SignedRequestView(request: request) }
            }
    }

    private var box: String { decision.request?.box ?? "the box" }
    private func leave() { if let close { close() } else { dismiss() } }

    static func title(_ request: RequestModel?) -> String {
        guard let request else { return "Request" }
        if request.verifiedContent == nil { return "Not verified" }
        return request.isDangerous ? "\(Wording.dangerName(request.content?.tier)) request" : "Request"
    }

    // MARK: The two layouts

    #if os(macOS)
    private var page: some View {
        VStack(spacing: 0) {
            let columns = plan.columns
            if decision.phase == .loading {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 200)
            }
            ForEach(columns.top, id: \.self) { part in view(of: part) }
            if !columns.agent.isEmpty || !columns.facts.isEmpty {
                HStack(alignment: .top, spacing: 0) {
                    column {
                        VStack(alignment: .leading, spacing: Metrics.gap + 2) {
                            ForEach(columns.agent, id: \.self) { part in view(of: part) }
                        }
                        .padding(Metrics.pad)
                    }
                    .frame(minWidth: 240, maxWidth: 340)
                    Divider()
                    column {
                        VStack(alignment: .leading, spacing: Metrics.gap) {
                            ForEach(columns.facts, id: \.self) { part in
                                if part != columns.facts.first { Divider() }
                                view(of: part)
                            }
                        }
                        .padding(Metrics.pad)
                    }
                }
                .fixedSize(horizontal: false, vertical: panelHeight != nil)
            } else if panelHeight == nil {
                Spacer(minLength: 0)
            }
            Divider()
            VStack(alignment: .leading, spacing: 10) {
                notices
                HStack(spacing: 12) {
                    if plan.parts.contains(.note) {
                        NoteField(note: $note, isBordered: true)
                    } else {
                        Spacer(minLength: 0)
                    }
                    bar.frame(width: plan.actions == .denyOnly || plan.actions == .close ? 160 : 320)
                }
                if !plan.parts.contains(.notVerified) { signedButton }
            }
            .padding(.horizontal, Metrics.pad).padding(.vertical, 12)
        }
        // A split view asks for the smallest size. Text in a column one letter wide would make that
        // higher than any window.
        .frame(minWidth: panelHeight == nil ? 560 : nil)
        .navigationTitle(Self.title(decision.request))
    }

    @ViewBuilder private func column(@ViewBuilder _ content: () -> some View) -> some View {
        if let panelHeight {
            FittedScroll(maxHeight: panelHeight) { content() }
        } else {
            ScrollView { content() }.frame(maxHeight: .infinity)
        }
    }

    private var signedButton: some View {
        Button("Signed request…") { showsSigned = true }
            .buttonStyle(.link).font(.footnote).disabled(decision.request == nil)
    }
    #else
    /// With the largest text the two buttons would cover half of the screen, and the request would open
    /// with nothing of it in view. Then they are the end of the page.
    private var barIsInPage: Bool { typeSize >= .accessibility3 }

    private var page: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                // Very large, they would cover the page from below. Then they are its first lines.
                if typeSize.isAccessibilitySize {
                    VStack(spacing: 10) { notices }.padding(.horizontal, Metrics.pad)
                }
                if decision.phase == .loading {
                    ProgressView().frame(maxWidth: .infinity, minHeight: 240)
                }
                let bands: Set<RequestPlan.Part> = [.danger, .outcome, .notVerified, .update, .elsewhere, .refusedBefore]
                ForEach(plan.parts.filter(bands.contains), id: \.self) { part in view(of: part) }
                VStack(alignment: .leading, spacing: Metrics.gap + 4) {
                    ForEach(plan.parts.filter { !bands.contains($0) }, id: \.self) { part in
                        if [.capabilities, .risks, .terms, .note].contains(part) { Divider() }
                        view(of: part)
                    }
                }
                .padding(Metrics.pad)
                if barIsInPage { bar.padding(.horizontal, Metrics.pad).padding(.bottom, Metrics.pad) }
            }
        }
        .scrollPosition($scroll)
        .scrollDismissesKeyboard(.interactively)
        .scrollEdgeEffectStyle(.hard, for: .bottom)
        .plainContent()
        .safeAreaBar(edge: .bottom) {
            if !barIsInPage {
                VStack(spacing: 10) {
                    if !typeSize.isAccessibilitySize { notices }
                    bar
                }
                .padding(.horizontal, Metrics.pad).padding(.bottom, 6)
            }
        }
        .navigationTitle(Self.title(decision.request))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu("More", systemImage: "ellipsis") {
                    Button("Signed request", systemImage: "signature") { showsSigned = true }
                        .disabled(decision.request == nil)
                    Button("Look again", systemImage: "arrow.clockwise") { Task { await decision.reload() } }
                }
            }
        }
        // The actions of the request take the place of the tabs.
        .toolbarVisibility(.hidden, for: .tabBar)
    }
    #endif

    // MARK: Parts

    @ViewBuilder private func view(of part: RequestPlan.Part) -> some View {
        let request = decision.request
        let content = request?.verifiedContent
        switch part {
        case .danger:
            if let content { DangerBand(content: content) }
        case .outcome: outcome
        case .notVerified:
            Banner(Wording.notVerified(request?.failure)) { Button("Show what arrived") { showsSigned = true } }
        case .update: Banner(Wording.updateToDecide)
        case .elsewhere:
            if case .elsewhere(let devices)? = request?.decidability { Banner(Wording.elsewhere(devices)) }
        case .refusedBefore:
            if let refusal = request?.lastRefusal { Banner(Wording.refusedBefore(refusal, box: box)) }
        case .requester:
            if let request, let content {
                RequesterSection(request: request, content: content, showsTime: isOpen && !request.isDangerous)
            }
        case .summary:
            if let request, let content { FactLine(request: request, content: content) }
        case .words:
            if let content { AgentLetter(explanation: content.explanation) }
        case .capabilities, .risks:
            if let request, let content {
                VStack(alignment: .leading, spacing: Metrics.gap) {
                    if part == plan.firstFact { CheckedHead(request: request, content: content, isOpen: isOpen) }
                    if part == .risks {
                        RisksSection(content: content)
                    } else {
                        CapabilitiesSection(request: request, content: content, decision: isDecidable ? decision : nil)
                    }
                }
            }
        case .terms:
            if let request, let grant = content?.grant {
                TermsSection(
                    request: request, grant: grant, lifetime: $lifetime,
                    isEditable: isDecidable && decision.phase == .open, scope: scope,
                    pick: { decision.pick($0, of: request) })
            }
        case .note:
            NoteField(note: $note).disabled(decision.phase != .open)
        }
    }

    private var isOpen: Bool {
        switch decision.phase {
        case .open, .working: true
        default: false
        }
    }
    /// Approve is possible in principle, so there is something to tick and to choose.
    private var isDecidable: Bool { isOpen && decision.request?.canApprove == true }

    @ViewBuilder private var outcome: some View {
        Live { now in
            if let message = Wording.outcome(decision.phase, box: box, now: now) {
                OutcomeHeader(message: message, receipt: receipt, reason: orchestratorReason) {
                    if let openGrant, let grant = receipt?.grant, case .decidedHere = decision.phase {
                        Button("Show the access") { openGrant(grant) }
                    }
                    if case .unavailable = decision.phase {
                        AsyncButton("Try again") {
                            await session.reconnect()
                            await decision.reload()
                        }
                    }
                }
            }
        }
    }

    private var orchestratorReason: AgentText? {
        if case .decidedElsewhere(let resolution, _) = decision.phase { resolution.orchestratorReason } else { nil }
    }

    /// The pick on screen, then what was signed here. What another device picked nobody here knows.
    private var scope: GrantScope? { isOpen ? decision.scope : receipt?.scope }

    private var receipt: DecisionReceipt? {
        switch decision.phase {
        case .decidedHere(let receipt), .waitingForBox(let receipt, _): receipt
        default: nil
        }
    }

    // MARK: Actions

    private var bar: some View {
        ActionBar(
            actions: plan.actions, request: decision.request, decision: decision,
            options: ApprovalOptions(lifetime: lifetime, note: NoteText.toSend(note), scope: decision.scope,
                refused: decision.answer.refused),
            close: leave)
    }

    /// Above the buttons, so that it is seen wherever the page is scrolled to.
    @ViewBuilder private var notices: some View {
        if let notice = decision.notice {
            NoticeCard(message: Wording.notice(notice)) {
                Button("OK") { decision.dismissNotice() }
            }
            .transition(.opacity)
        }
        if isOpen, let request = decision.request, request.canDeny {
            switch decision.readiness {
            case .notConnected:
                NoticeCard(
                    message: Message(
                        look: .caution, symbol: "wifi.exclamationmark", title: "Not connected",
                        lines: ["You can read this, but not answer it now."])
                ) {
                    AsyncButton("Try again") { await session.reconnect() }
                }
            case .pairAgain where decision.notice != .biometryChanged:
                NoticeCard(message: Wording.notice(.biometryChanged)) { EmptyView() }
            default: EmptyView()
            }
        }
    }
}

/// How a request ended, over the request itself.
struct OutcomeHeader<Actions: View>: View {
    let message: Message
    let receipt: DecisionReceipt?
    var reason: AgentText?
    @ViewBuilder var actions: Actions

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Image(systemName: message.symbol).font(.system(.largeTitle)).foregroundStyle(message.look.tone)
                .accessibilityHidden(true)
            Text(message.title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            ForEach(message.lines, id: \.self) { Text($0).font(.body).foregroundStyle(.secondary) }
            if let reason { OrchestratorReason(reason: reason) }
            if let command = message.command { CommandText(command) }
            FlexRow(spacing: 16) { actions }.textButtons().fontWeight(.semibold)
                .multilineTextAlignment(.leading)
            if let receipt {
                DisclosureGroup {
                    Text(verbatim: receipt.digest)
                        .font(.caption.monospaced()).unhyphenated().foregroundStyle(.secondary).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } label: {
                    Text("Your signed answer").multilineTextAlignment(.leading)
                }
                .font(.footnote)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, Metrics.pad).padding(.vertical, 18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
    }
}

/// A short message above the buttons. Opaque: it stands over the end of the page.
struct NoticeCard<Actions: View>: View {
    let message: Message
    @ViewBuilder var actions: Actions

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: message.symbol).foregroundStyle(message.look.tone).accessibilityHidden(true)
            FlexRow(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(message.title).font(.subheadline.weight(.semibold))
                    ForEach(message.lines, id: \.self) { Text($0).font(.footnote).foregroundStyle(.secondary) }
                }
                Spacer(minLength: 0)
                actions.font(.subheadline.weight(.semibold)).textButtons()
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Self.background, in: RoundedRectangle(cornerRadius: 16))
        .accessibilityElement(children: .contain)
    }

    private static var background: Color {
        #if os(macOS)
        Color(nsColor: .controlBackgroundColor)
        #else
        Color(uiColor: .secondarySystemBackground)
        #endif
    }
}

/// The bytes the box signed, for a careful look.
struct SignedRequestView: View {
    let request: RequestModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if request.failure != nil {
                        Banner(Wording.notVerified(request.failure)).padding(.horizontal, -Metrics.pad)
                    }
                    part("SHA-256 of the signed bytes", request.digest)
                    if let key = request.boxKeyFingerprint {
                        part("Key it says it is signed with", Fingerprint.grouped(key))
                    }
                    part("Signed bytes", request.rawJSON.isEmpty ? "Empty, or not readable as text" : request.rawJSON)
                }
                .padding(Metrics.pad)
            }
            .navigationTitle("Signed request")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        #if os(macOS)
        .frame(width: 560, height: 480)
        #endif
    }

    private func part(_ name: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            Text(verbatim: value).font(.caption.monospaced()).unhyphenated().textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension EnvironmentValues {
    /// The most height the content of the Mac panel may take, without its header and its actions. `nil`
    /// outside the panel: a window has a height of its own.
    @Entry var panelHeight: CGFloat?
}

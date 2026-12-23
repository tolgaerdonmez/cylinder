import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// Pairs this device: a link, the owner's agreement, six words to compare, the result.
public struct PairingView<Scanner: View>: View {
    private let session: any SessionProviding
    private let reason: UnpairedReason
    private let scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?

    @State private var isScanning = false
    @State private var isPasting = false
    @State private var pasted = ""
    @State private var deviceName: String
    @FocusState private var focused: Field?
    @Environment(\.approverClock) private var clock

    private enum Field { case link, name }

    /// - Parameters:
    ///   - deviceName: the system's name of this device, as a start.
    ///   - scanner: a view that looks for a QR code and calls `found` with its text. `nil`: no camera.
    public init(
        session: any SessionProviding, reason: UnpairedReason, deviceName: String,
        scanner: ((_ found: @escaping (String) -> Void) -> Scanner)?
    ) {
        self.session = session
        self.reason = reason
        self.scanner = scanner
        _deviceName = State(initialValue: DeviceName.suggestion(from: deviceName))
    }

    private var pairing: any PairingProviding { session.pairing }

    public var body: some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: Metrics.gap + 4) { content }
                    .padding(Metrics.pad)
                    #if os(iOS)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .card(lifted: 0).padding(Space.m)
                    #endif
                    .frame(maxWidth: 520, alignment: .leading)
                    .frame(maxWidth: .infinity)
            }
            // The keyboard lifts the bar over the field that is filled in. The field also grows with
            // the link.
            .onScrollGeometryChange(for: CGFloat.self) {
                $0.containerSize.height - $0.contentInsets.top - $0.contentInsets.bottom
            } action: { _, _ in show(focused, scroll) }
            .onChange(of: focused) { show(focused, scroll) }
            .onChange(of: pasted) { show(focused, scroll) }
        }
        .onChange(of: isPasting, initial: true) { if isPasting { focused = .link } }
        .plainContent()
        .safeAreaBar(edge: .bottom) {
            VStack(spacing: 10) { actions }
                .controlSize(.large)
                .frame(maxWidth: 520)
                .padding(.horizontal, Metrics.pad).padding(.bottom, 10)
        }
        .calmChange(of: pairing.phase)
        .onChange(of: pairing.phase) {
            isScanning = false
            isPasting = false
            AccessibilityNotification.ScreenChanged().post()
        }
        .sheet(isPresented: $isScanning) {
            NavigationStack {
                scanner?({ found in
                    guard isScanning else { return }
                    isScanning = false
                    Task { await pairing.open(link: found, source: .scanned) }
                })
                .navigationTitle("Scan the code")
                .inlineTitle()
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { isScanning = false } } }
            }
        }
    }

    private func show(_ field: Field?, _ scroll: ScrollViewProxy) {
        if let field { scroll.scrollTo(field, anchor: .center) }
    }

    /// For the gallery: as after "Paste a link".
    func pasting(_ link: String) -> Self {
        var copy = self
        copy._isPasting = State(initialValue: true)
        copy._pasted = State(initialValue: link)
        return copy
    }

    // MARK: What it says

    @ViewBuilder private var content: some View {
        switch pairing.phase {
        case .idle: start
        case .offered(let offer): offered(offer)
        case .claiming:
            head("hourglass", "Making this device's keys", "They stay on this device. It asks once whether it is you.")
            ProgressView()
        case .keyCheck(let words, let owner, let expiresAt): keyCheck(words, owner, expiresAt)
        case .paired:
            head("checkmark.circle.fill", "Paired", "This device can now answer your agents' requests.", tone: AnyShapeStyle(Tone.good))
        case .failed(let failure):
            let message = Wording.pairing(failure, now: clock.now())
            head(message.symbol, message.title, tone: message.look.tone)
            ForEach(message.lines, id: \.self) { Text($0).foregroundStyle(.secondary) }
            if let command = message.command { CommandText(command) }
        }
    }

    @ViewBuilder private var start: some View {
        if let message = Wording.unpaired(reason) {
            Banner(message).padding(.horizontal, -Metrics.pad)
        }
        head(
            "cylinder.split.1x2.fill", "Pair this device",
            "Then you can approve and deny here what your agents ask for.")
        VStack(alignment: .leading, spacing: 12) {
            #if os(iOS)
            step(1, "On your Mac, open Cylinder Approver, then Boxes, then “Add an approver device”.")
            step(2, scanner == nil ? "Copy the link from there and paste it here." : "Scan the code it shows.")
            Text("Without the Mac app, run this in a terminal:").font(.footnote).foregroundStyle(.secondary)
            #else
            step(1, "Run this in a terminal on this Mac:")
            #endif
            CommandText("cy device pair")
            #if os(macOS)
            step(2, "Open the link it prints, or paste it here.")
            #endif
        }
        if isPasting {
            TextField("cylinder-approver://pair…", text: $pasted, axis: .vertical)
                .textFieldStyle(.roundedBorder).font(.callout.monospaced()).unhyphenated().lineLimit(1...4)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never).keyboardType(.URL)
                #endif
                .accessibilityLabel("Pairing link")
                .focused($focused, equals: .link).id(Field.link)
        }
    }

    @ViewBuilder private func offered(_ offer: OfferModel) -> some View {
        head(
            "link", "Pair with this hub?",
            offer.source == .openedByAnotherProgram
                ? "Another program opened this link. Go on only if you just started a pairing yourself."
                : "Nothing was sent yet.")
        VStack(alignment: .leading, spacing: 12) {
            fact("Address", offer.hubAddress)
            fact("Owner key", Fingerprint.grouped(offer.ownerFingerprint))
        }
        VStack(alignment: .leading, spacing: 6) {
            Text("Name of this device").font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            TextField("Name", text: $deviceName).textFieldStyle(.roundedBorder)
                .focused($focused, equals: .name).id(Field.name)
            if !DeviceName.isAllowed(deviceName) {
                Text("One line, 1 to 40 characters.").font(.footnote).foregroundStyle(Tone.caution)
            }
        }
        if offer.presence == .softwareOnly {
            Banner(
                Message(
                    look: .caution, symbol: "hammer", title: "A test build",
                    lines: ["Nothing protects its keys: approving asks for no face, finger or passcode."])
            )
            .padding(.horizontal, -Metrics.pad)
        }
        if offer.presence == .passcodeOnly {
            Banner(
                Message(
                    look: .caution, symbol: "lock.trianglebadge.exclamationmark", title: "Only a passcode",
                    lines: [
                        "No face or finger is set up here, so approving would ask for the passcode. That is weaker: whoever knows it can approve."
                    ])
            )
            .padding(.horizontal, -Metrics.pad)
        }
        TimeLeft(end: offer.expiresAt, urgentBelow: 120)
    }

    @ViewBuilder private func keyCheck(_ words: [String], _ owner: String, _ expiresAt: Date) -> some View {
        head("eye", "The words of this device")
        SixWords(words: words)
        VStack(alignment: .leading, spacing: 8) {
            Text("Your Mac asks up to three times, each time with six words. Confirm only when they are exactly these.")
                .fontWeight(.medium)
            Text("Some of the Mac's words are wrong on purpose. Cancel those, and it asks again.")
                .foregroundStyle(.secondary)
        }
        .fixedSize(horizontal: false, vertical: true)
        fact("Owner key", Fingerprint.grouped(owner))
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text("Waiting for your Mac").foregroundStyle(.secondary)
            Spacer(minLength: 0)
            TimeLeft(end: expiresAt, urgentBelow: 120)
        }
    }

    private func head(
        _ symbol: String, _ title: String, _ line: String? = nil, tone: AnyShapeStyle = AnyShapeStyle(.tint)
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Image(systemName: symbol).font(.system(.largeTitle)).foregroundStyle(tone).accessibilityHidden(true)
            Text(title).font(.title.weight(.bold)).accessibilityAddTraits(.isHeader)
            if let line { Text(line).foregroundStyle(.secondary) }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.top, 12)
    }

    private func step(_ number: Int, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(verbatim: "\(number)").font(.body.weight(.semibold)).foregroundStyle(.secondary)
            Text(text).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    private func fact(_ name: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            Text(verbatim: value).font(.callout.monospaced()).unhyphenated().textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    // MARK: What can be done

    @ViewBuilder private var actions: some View {
        switch pairing.phase {
        case .idle:
            if isPasting {
                AsyncButton {
                    await pairing.open(link: pasted.trimmingCharacters(in: .whitespacesAndNewlines), source: .pasted)
                    pasted = ""
                } label: { label("Continue") }
                .buttonStyle(.glassProminent)
                .disabled(pasted.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button { isPasting = false } label: { label("Cancel") }.buttonStyle(.glass)
            } else if scanner != nil {
                Button { isScanning = true } label: { label("Scan the code") }.buttonStyle(.glassProminent)
                Button { isPasting = true } label: { label("Paste a link") }.buttonStyle(.glass)
            } else {
                Button { isPasting = true } label: { label("Paste a link") }.buttonStyle(.glassProminent)
            }
        case .offered(let offer):
            let presence = offer.declaredPresence
            AsyncButton {
                if let presence { await pairing.accept(deviceName: deviceName, presence: presence) }
            } label: { label(presence == .passcode ? "Pair with the passcode" : "Pair") }
            .buttonStyle(.glassProminent)
            .disabled(!DeviceName.isAllowed(deviceName) || presence == nil)
            stop("Cancel")
        case .claiming, .keyCheck: stop("Stop")
        case .paired: EmptyView()
        case .failed:
            AsyncButton { await pairing.cancel() } label: { label("Start again") }.buttonStyle(.glassProminent)
        }
    }

    private func stop(_ title: String) -> some View {
        AsyncButton { await pairing.cancel() } label: { label(title) }.buttonStyle(.glass)
    }

    private func label(_ text: String) -> some View {
        Text(text).fontWeight(.semibold).frame(maxWidth: .infinity)
    }
}

extension OfferModel {
    /// What the claim says this device asks for before it signs. `nil`: it cannot pair.
    var declaredPresence: DevicePresence? {
        switch presence {
        case .biometry: .biometry
        case .passcodeOnly: .passcode
        case .softwareOnly: .absent
        case .unavailable: nil
        }
    }
}

extension PairingView where Scanner == EmptyView {
    /// Without a camera.
    public init(session: any SessionProviding, reason: UnpairedReason, deviceName: String) {
        self.init(session: session, reason: reason, deviceName: deviceName, scanner: nil)
    }
}

/// The words of the key check, numbered, in two columns. Large: the owner reads them from here while he
/// looks at another screen.
struct SixWords: View {
    let words: [String]
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let columns = Array(
            repeating: GridItem(.flexible(), alignment: .leading), count: typeSize.isAccessibilitySize ? 1 : 2)
        LazyVGrid(columns: columns, alignment: .leading, spacing: 12) {
            ForEach(Array(words.enumerated()), id: \.offset) { index, word in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: "\(index + 1)").font(.footnote).foregroundStyle(.secondary).monospacedDigit()
                    Text(verbatim: word).font(.title.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.6)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .padding(16)
        .background(.fill.quaternary, in: RoundedRectangle(cornerRadius: 14))
    }
}

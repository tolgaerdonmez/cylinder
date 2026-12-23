#if os(macOS)
import ApprovalProtocol
import ApproverCore
import CoreImage.CIFilterBuiltins
import SwiftUI

/// "Add an approver device" on the Mac. It runs `cy device pair`; the owner-key prompt is `cy`'s own.
struct AddDeviceView: View {
    let admin: any DeviceAdminProviding
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add an approver device").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            content
            Spacer(minLength: 0)
            HStack {
                // Where `cy` normally is, it says nothing. From elsewhere it is worth a look, in full.
                if let path = admin.cyPath, !DeviceAdmins.isUsualPlace(path) {
                    Text(verbatim: "Runs \(path)").font(.footnote).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
                buttons
            }
        }
        .padding(24)
        .frame(width: 460, height: 480, alignment: .topLeading)
        .onDisappear { admin.reset() }
    }

    @ViewBuilder private var content: some View {
        switch admin.phase {
        case .idle, .removing, .removed:
            Text("The new device can answer your agents' requests, strong ones too. You need it at hand, and your owner key.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        case .unavailable(let command):
            Text("The program cy was not found on this Mac. Run this in a terminal instead:").foregroundStyle(.secondary)
            CommandText(command)
        case .starting: ProgressView("Starting…")
        case .offer(let link, let expiresAt):
            HStack(alignment: .top, spacing: 20) {
                QRCode(text: link).frame(width: 220, height: 220)
                VStack(alignment: .leading, spacing: 12) {
                    Text("Open Cylinder Approver on the new device and scan this code.")
                    TimeLeft(end: expiresAt, urgentBelow: 120)
                    CopyButton(text: link)
                }
                .fixedSize(horizontal: false, vertical: true)
            }
        case .claimed(let name, let platform, let presence, let replaces):
            Text(verbatim: "“\(name)” wants to join").font(.headline)
            Label {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Look at the device. cy asks up to three times; confirm only the words you see there, cancel the others.")
                        .font(.title3.weight(.medium))
                    Text("Some of the words are wrong on purpose. If none of them are on the device, cancel all: then somebody else opened your code.")
                        .foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: platform == .ios ? "iphone" : "laptopcomputer").font(.title).foregroundStyle(.tint)
            }
            Text(verbatim: "\(Wording.platform(platform)) · approves with \(Wording.presence(presence, on: platform))")
                .font(.footnote).foregroundStyle(.secondary)
            if replaces != nil {
                Text(verbatim: "It takes the place of the device “\(name)” you have now.")
                    .font(.footnote.weight(.medium)).foregroundStyle(Tone.caution)
            }
        case .confirmed, .rejected, .expired, .failed:
            if let message = Self.result(admin.phase) { Banner(message).padding(.horizontal, -Metrics.pad) }
        }
    }

    @ViewBuilder private var buttons: some View {
        switch admin.phase {
        case .idle, .removing, .removed:
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            AsyncButton("Show the code") { await admin.addDevice() }.buttonStyle(.borderedProminent)
        case .starting, .offer: stop("Cancel")
        case .claimed: stop("Stop, do not add it")
        case .rejected, .expired, .failed:
            AsyncButton("Start again") { await admin.addDevice() }
            Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
        case .unavailable, .confirmed: Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
        }
    }

    private func stop(_ title: String) -> some View {
        AsyncButton(title) {
            await admin.cancel()
            if case .rejected = admin.phase { return }
            dismiss()
        }
    }

    static func result(_ phase: DeviceAdminPhase) -> Message? {
        switch phase {
        case .confirmed:
            Message(look: .good, symbol: "checkmark.circle.fill", title: "The device is paired")
        case .rejected(let reason):
            Message(
                look: .neutral, symbol: "hand.raised", title: "Not paired",
                lines: [
                    reason == "declined"
                        ? "You cancelled, or confirmed words that are not the device's. Nothing was added."
                        : "The new device did not pass the check (\(reason)). It cannot approve anything."
                ])
        case .expired:
            Message(look: .neutral, symbol: "clock.badge.xmark", title: "The code ran out", lines: ["No device was added."])
        case .failed(let text):
            Message(look: .caution, symbol: "exclamationmark.circle", title: "That did not work", lines: [text])
        default: nil
        }
    }

    /// What removing `name` says.
    static func removal(_ phase: DeviceAdminPhase, name: String) -> Message? {
        switch phase {
        case .removing(name): Message(look: .neutral, symbol: "hourglass", title: "Waiting for your owner key…")
        case .removed(name): Message(look: .good, symbol: "checkmark.circle.fill", title: "Removed")
        case .unavailable(let command):
            Message(
                look: .caution, symbol: "terminal", title: "Run this in a terminal",
                lines: ["The program cy was not found on this Mac."], command: command)
        case .rejected, .failed: result(phase)
        default: nil
        }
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
                .padding(12).background(Color.white, in: RoundedRectangle(cornerRadius: 10))
                .accessibilityElement().accessibilityLabel("QR code for the new device")
        }
    }
}

struct CopyButton: View {
    let text: String
    @State private var isCopied = false

    var body: some View {
        Button(isCopied ? "Copied" : "Copy the link") {
            #if os(macOS)
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
            #else
            UIPasteboard.general.string = text
            #endif
            isCopied = true
        }
    }
}
#endif

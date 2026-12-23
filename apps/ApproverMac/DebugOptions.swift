#if DEBUG
import AppKit
import ApprovalKeys
@testable import ApproverCore
import ServiceManagement

/// What a debug build does instead of touching the Mac it runs on: no notification permission, no
/// login item, and `cy` only when it is named. Not in a release build.
///
///   -background YES  never in front, never with the keyboard, nothing in the menu bar (`QuietPanel`)
///   -pair <link>     pairs with the fake hub at once, as "demo Mac"
///   -touchid <how>   plays Touch ID, so that a strong request can be approved: `dialog` asks in a
///                    dialog of another program, `approve` and `cancel` answer by themselves, `wait`
///                    never does. The keys say `biometry` and are software: for the fake hub, never for
///                    a real box
///   -cy <path>       the program for "Add an approver device"; without it, `cy` counts as missing
///   -dark YES|NO     the look of the panel and the windows, whatever the system has
@MainActor
enum DebugOptions {
    static let isInBackground = UserDefaults.standard.bool(forKey: "background")

    static func apply() {
        guard UserDefaults.standard.object(forKey: "dark") != nil else { return }
        NSApp.appearance = NSAppearance(named: UserDefaults.standard.bool(forKey: "dark") ? .darkAqua : .aqua)
    }

    /// `false` without the option.
    static func pair(_ session: any SessionProviding) async -> Bool {
        guard let link = UserDefaults.standard.string(forKey: "pair") else { return false }
        PretendTouchID.isPairing = true
        await session.pairing.open(link: link, source: .pasted)
        await session.pairing.accept(deviceName: "demo Mac", presence: touchID == nil ? .absent : .biometry)
        PretendTouchID.isPairing = false
        return true
    }

    private static var touchID: PretendTouchID.Answer? {
        guard let answer = UserDefaults.standard.string(forKey: "touchid").map(PretendTouchID.Answer.init(rawValue:))
        else { return nil }
        // A dialog would take the keyboard.
        return answer == nil || (answer == .dialog && isInBackground) ? .wait : answer
    }

    static func keyStore() -> (any KeyStore)? {
        guard let answer = touchID else { return nil }
        return KeyStores.inMemory { prompt throws(KeyError) in try await PretendTouchID.ask(prompt, answer) }
    }

    static func admin() -> any DeviceAdminProviding {
        CyDeviceCommand(places: UserDefaults.standard.string(forKey: "cy").map { [$0] } ?? [])
    }

    static func loginItem() -> any LoginItem.Service { PretendLoginItem() }

    private final class PretendLoginItem: LoginItem.Service {
        private(set) var status = SMAppService.Status.notRegistered
        func register() { status = .enabled }
        func unregister() { status = .notRegistered }
    }
}

@MainActor
private enum PretendTouchID {
    enum Answer: String { case dialog, approve, cancel, wait }

    /// `-pair` stands for the owner's finger too.
    static var isPairing = false

    static func ask(_ prompt: PresencePrompt, _ answer: Answer) async throws(KeyError) {
        let isGiven: Bool
        switch isPairing ? .approve : answer {
        case .approve: isGiven = true
        case .cancel: isGiven = false
        case .wait:
            NSLog("the prompt is up")
            try? await Task.sleep(for: .seconds(3600))
            NSLog("the prompt is gone")
            isGiven = false
        case .dialog: isGiven = try await dialog(prompt)
        }
        if !isGiven { throw .presenceCancelled }
    }

    /// Like the real prompt it belongs to another program, takes the keyboard, and goes away when the
    /// task is cancelled.
    private static func dialog(_ prompt: PresencePrompt) async throws(KeyError) -> Bool {
        let dialog = Process()
        dialog.executableURL = URL(filePath: "/usr/bin/osascript")
        dialog.arguments = [
            "-e", "on run argv", "-e", "display dialog (item 1 of argv) buttons {\"Cancel\", \"Touch\"} cancel button 1",
            "-e", "end run", "Pretend Touch ID: \(prompt.reason)",
        ]
        dialog.standardOutput = FileHandle.nullDevice
        dialog.standardError = FileHandle.nullDevice
        let ended = AsyncStream<Int32> { stream in
            dialog.terminationHandler = {
                stream.yield($0.terminationStatus)
                stream.finish()
            }
        }
        do { try dialog.run() } catch { throw .presenceFailed }
        return await withTaskCancellationHandler {
            for await status in ended { return status == 0 }
            return false
        } onCancel: {
            dialog.terminate()
        }
    }
}

struct PrintedNotifications: NotificationDelivery {
    func deliver(_ changes: NotificationChanges) async {
        for one in changes.post {
            NSLog("notification %@: %@ | %@ | %@", one.id, one.title, one.body, one.link?.absoluteString ?? "no link")
        }
        if !changes.remove.isEmpty { NSLog("notifications removed: %@", changes.remove.joined(separator: ", ")) }
    }
}
#endif

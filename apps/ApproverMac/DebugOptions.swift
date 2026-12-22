#if DEBUG
import AppKit
import ApprovalKeys
@testable import ApproverCore
import ServiceManagement

/// What a debug build does instead of touching the Mac it runs on: no notification permission, no
/// login item, and `cy` only when it is named. Not in a release build.
///
///   -cy <path>    the program for "Add an approver device"; without it, `cy` counts as missing
///   -touchid YES  a dialog plays the Touch ID prompt, so that a strong request can be approved. The
///                 keys say `biometry` and are software: for the fake hub, never for a real box
///   -dark YES|NO  the look of the panel and the windows, whatever the system has
@MainActor
enum DebugOptions {
    static func apply() {
        guard UserDefaults.standard.object(forKey: "dark") != nil else { return }
        NSApp.appearance = NSAppearance(named: UserDefaults.standard.bool(forKey: "dark") ? .darkAqua : .aqua)
    }

    static func keyStore() -> (any KeyStore)? {
        guard UserDefaults.standard.bool(forKey: "touchid") else { return nil }
        return KeyStores.inMemory { prompt throws(KeyError) in try await PretendTouchID.ask(prompt) }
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

/// Like the real prompt it belongs to another program, takes the keyboard, and goes away when the task
/// is cancelled.
private enum PretendTouchID {
    static func ask(_ prompt: PresencePrompt) async throws(KeyError) {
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
        let isGiven = await withTaskCancellationHandler {
            for await status in ended { return status == 0 }
            return false
        } onCancel: {
            dialog.terminate()
        }
        if !isGiven { throw .presenceCancelled }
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

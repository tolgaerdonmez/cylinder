#if DEBUG
import ApprovalKeys
import ApprovalProtocol
import ApproverCore
import UIKit

/// What a debug build can do for a simulator, where no real key and no Face ID is used. Not in a
/// release build.
///
///   -faceid YES   a dialog plays the Face ID prompt, so that a strong request can be approved. The
///                 keys say `biometry` and are software: for the fake hub, never for a real box
///   -pair <link>  pairs with the fake hub at once, as "demo phone"
///   -camera YES   offers the scanner although a simulator has none, to look at the pages around it
@MainActor
enum DebugOptions {
    static var offersCamera: Bool { UserDefaults.standard.bool(forKey: "camera") }

    static func pair(_ session: any SessionProviding) async {
        guard let link = UserDefaults.standard.string(forKey: "pair"), case .unpaired = session.phase else { return }
        PretendFaceID.isPairing = true
        await session.pairing.open(link: link, source: .pasted)
        let hasFace = UserDefaults.standard.bool(forKey: "faceid")
        await session.pairing.accept(deviceName: "demo phone", presence: hasFace ? .biometry : .absent)
        PretendFaceID.isPairing = false
    }

    static func keyStore() -> (any KeyStore)? {
        UserDefaults.standard.bool(forKey: "faceid") ? PretendFaceStore() : nil
    }
}

private struct PretendFaceStore: KeyStore {
    private let keys = KeyStores.inMemory { prompt throws(KeyError) in try await PretendFaceID.ask(prompt) }

    var kind: KeyStoreKind { keys.kind }
    func presenceAvailability() -> PresenceAvailability { .biometry }
    func makeKeys(presence: DevicePresence) async throws(KeyError) -> any DeviceKeys {
        try await keys.makeKeys(presence: presence)
    }
    func load() async throws(KeyError) -> StoredPairing? { try await keys.load() }
    func save(_ made: any DeviceKeys, trust: PairingTrust) async throws(KeyError) {
        try await keys.save(made, trust: trust)
    }
    func updateTrust(_ trust: PairingTrust) async throws(KeyError) { try await keys.updateTrust(trust) }
    func wipe() async throws(KeyError) { try await keys.wipe() }
}

/// In a window of its own above the app, and gone when the task is cancelled, as the real prompt is.
@MainActor
private enum PretendFaceID {
    /// `-pair` stands for the owner's face too.
    static var isPairing = false

    static func ask(_ prompt: PresencePrompt) async throws(KeyError) {
        if isPairing { return }
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else {
            throw .presenceFailed
        }
        let window = UIWindow(windowScene: scene)
        window.windowLevel = .alert
        window.rootViewController = UIViewController()
        window.makeKeyAndVisible()
        let (answers, answer) = AsyncStream.makeStream(of: Bool.self)
        let alert = UIAlertController(title: "Pretend Face ID", message: prompt.reason, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in answer.yield(false) })
        alert.addAction(UIAlertAction(title: "Look", style: .default) { _ in answer.yield(true) })
        window.rootViewController?.present(alert, animated: true)
        // Ends without a value when the task is cancelled.
        var isGiven = false
        for await given in answers {
            isGiven = given
            break
        }
        window.isHidden = true
        window.windowScene = nil
        if !isGiven || Task.isCancelled { throw .presenceCancelled }
    }
}
#endif

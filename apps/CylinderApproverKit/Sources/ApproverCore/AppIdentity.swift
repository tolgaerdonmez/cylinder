import ApprovalKeys
import ApprovalProtocol
import Foundation

/// What the build settings wrote into the Info.plist of an app, the widget or the extension
/// (`apps/README.md`, "Signing"). The iPhone app, its widget and its extension have the same values,
/// which is how they share the Keychain item and the files.
public struct AppIdentity: Hashable, Sendable {
    public let keyStore: KeyStoreConfiguration
    /// iPhone only.
    public let appGroup: String?

    /// `nil` when the Info.plist lacks them: a build mistake.
    public init?(info: [String: Any]?) {
        func value(_ key: String) -> String? { (info?[key] as? String).flatMap { $0.isEmpty ? nil : $0 } }
        guard let service = value("ApproverKeychainService"), let group = value("ApproverKeychainGroup") else {
            return nil
        }
        keyStore = KeyStoreConfiguration(service: service, accessGroup: group)
        appGroup = value("ApproverAppGroup")
    }

    /// Where the display files go: the app group's folder on iPhone, Application Support on the Mac.
    /// Without a usable group, as in an unsigned build, the folder is this process's own.
    public func cacheDirectory() -> URL {
        #if os(iOS)
        if let appGroup,
            let shared = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
        {
            return shared.appending(path: "Approver")
        }
        #endif
        return URL.applicationSupportDirectory.appending(path: keyStore.service)
    }

    /// For the widget and the notification extension, which only read and make one call.
    public func readingConfiguration() -> SessionConfiguration? {
        guard let store = try? KeyStores.forThisBuild(keyStore) else { return nil }
        return SessionConfiguration(deviceModel: "", cacheDirectory: cacheDirectory(), keyStore: store)
    }
}

import ApprovalProtocol
import Foundation

/// The private halves of a device's keys, as their source gives them out: enclave blobs, which
/// only this Mac's or iPhone's chip can use, or raw software keys in a debug build.
///
/// **An enclave blob is a secret.** Any other program of the same user can use one it can read, so
/// blobs go into the Keychain item and nowhere else. They print as nothing, so a log line or a
/// crash report cannot carry them.
struct KeyBlobs: Codable, Hashable, Sendable, CustomStringConvertible, CustomDebugStringConvertible,
    CustomReflectable
{
    let auth: Data
    let decide: Data
    let kem: Data

    var description: String { "(key blobs)" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Where the private halves come from. Written into the record, so a build with enclave keys never
/// takes up software keys, and the other way round.
enum KeyOrigin: String, Codable, Sendable {
    case software
    case enclave
}

/// Everything about a device's keys that is stored.
struct KeyMaterial: Hashable, Sendable {
    let origin: KeyOrigin
    let blobs: KeyBlobs
    let publicKeys: DevicePublicKeys
    let presence: DevicePresence
    /// The system's hash of the enrolled fingers or faces when the decide key was made. It only
    /// helps to name a failure; the enclave itself refuses the key after a change.
    let biometryState: Data?
}

/// Makes keys, and turns stored ones into signers again.
protocol KeySource: Sendable {
    var origin: KeyOrigin { get }
    func availability() -> PresenceAvailability
    func make(presence: DevicePresence) throws(KeyError) -> KeyMaterial
    /// Fails when this device cannot use the auth key, or when a public key is not the stored one.
    func authSigner(for material: KeyMaterial) throws(KeyError) -> any MessageSigner
    /// Never fails: what is wrong with a decide key shows when it signs, and reading goes on.
    func decideSigner(
        for material: KeyMaterial, prompt: PresencePrompt, memory: PresenceMemory?
    ) -> any MessageSigner
    /// `nil` where every signature has to ask.
    func makeMemory(for material: KeyMaterial) -> PresenceMemory?
}

/// The `DeviceKeys` of every backend.
struct SourcedDeviceKeys: DeviceKeys {
    let material: KeyMaterial
    let auth: any MessageSigner
    let presenceMemory: PresenceMemory?
    private let source: any KeySource

    init(_ material: KeyMaterial, from source: any KeySource) throws(KeyError) {
        self.material = material
        self.source = source
        auth = try source.authSigner(for: material)
        presenceMemory = source.makeMemory(for: material)
    }

    var publicKeys: DevicePublicKeys { material.publicKeys }
    var presence: DevicePresence { material.presence }
    func decide(prompt: PresencePrompt, isRemembered: Bool) -> any MessageSigner {
        source.decideSigner(for: material, prompt: prompt, memory: isRemembered ? presenceMemory : nil)
    }
}

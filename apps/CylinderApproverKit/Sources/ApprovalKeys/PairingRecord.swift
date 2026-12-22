import ApprovalProtocol
import Foundation

/// The value of the one Keychain item: the keys and whom this device trusts. The item is the only
/// place it is ever written to.
struct PairingRecord: Hashable, Sendable {
    static let version = 1

    let keys: KeyMaterial
    let trust: PairingTrust

    init(keys: KeyMaterial, trust: PairingTrust) {
        self.keys = keys
        self.trust = trust
    }

    func encoded() throws(KeyError) -> Data {
        do {
            return try JSONEncoder().encode(Stored(self))
        } catch {
            throw .other("the pairing record cannot be written")
        }
    }

    /// `nil` for a version this build does not know: not paired. Anything else that is not a
    /// complete record of `origin` keys throws, and is never taken up in part.
    static func decode(_ data: Data, origin: KeyOrigin) throws(KeyError) -> PairingRecord? {
        guard let version = try? JSONDecoder().decode(Version.self, from: data) else { throw .itemUnreadable }
        guard version.v == Self.version else { return nil }
        guard let stored = try? JSONDecoder().decode(Stored.self, from: data), stored.keys == origin,
            stored.device_id == stored.auth_key.deviceID
        else { throw .itemUnreadable }
        return PairingRecord(stored)
    }

    private init(_ stored: Stored) {
        keys = KeyMaterial(
            origin: stored.keys,
            blobs: KeyBlobs(auth: stored.auth_blob, decide: stored.decide_blob, kem: stored.kem_blob),
            publicKeys: DevicePublicKeys(auth: stored.auth_key, decide: stored.decide_key, kem: stored.kem_key),
            presence: stored.presence, biometryState: stored.biometry_state)
        trust = PairingTrust(
            deviceID: stored.device_id, deviceName: stored.name, ownerKey: stored.owner_key, roster: stored.roster,
            rosterVersion: stored.roster_version, hubURLs: stored.hub_urls)
    }

    private struct Version: Decodable {
        let v: Int
    }

    /// The names are the format. A change of meaning gets a new `v`.
    // swift-format-ignore: AlwaysUseLowerCamelCase
    private struct Stored: Codable {
        let v: Int
        let keys: KeyOrigin
        let auth_blob, decide_blob, kem_blob: Data
        let auth_key, decide_key: PublicKey
        let kem_key: PublicKey?
        let presence: DevicePresence
        let biometry_state: Data?
        let device_id, name: String
        let owner_key: PublicKey
        let roster: SignedObject
        let roster_version: Int
        let hub_urls: [String]

        init(_ record: PairingRecord) {
            v = PairingRecord.version
            keys = record.keys.origin
            auth_blob = record.keys.blobs.auth
            decide_blob = record.keys.blobs.decide
            kem_blob = record.keys.blobs.kem
            auth_key = record.keys.publicKeys.auth
            decide_key = record.keys.publicKeys.decide
            kem_key = record.keys.publicKeys.kem
            presence = record.keys.presence
            biometry_state = record.keys.biometryState
            device_id = record.trust.deviceID
            name = record.trust.deviceName
            owner_key = record.trust.ownerKey
            roster = record.trust.roster
            roster_version = record.trust.rosterVersion
            hub_urls = record.trust.hubURLs
        }
    }
}

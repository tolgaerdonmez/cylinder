// The pairing link, the form of a claim and the six words (contract 5.3, `pairing.rs`).
import CryptoKit
import Foundation

enum PairingOfferImplementation {
    private static let start = "cylinder-approver://pair?"

    /// Read by hand: `URLComponents` repairs what it is given. Unknown parameters are ignored.
    static func parse(_ link: String) throws(PairingOfferError) -> PairingOffer {
        let bytes = Array(link.utf8)
        guard bytes.starts(with: start.utf8) else { throw .notAPairingLink }
        let parameters = bytes.dropFirst(start.utf8.count)
            .split(separator: UInt8(ascii: "&"), omittingEmptySubsequences: false)

        /// The value of a parameter that is there exactly once.
        func value(_ name: String) throws(PairingOfferError) -> String {
            let prefix = Array("\(name)=".utf8)
            let found = parameters.filter { $0.starts(with: prefix) }
            guard found.count == 1, let text = percentDecoded(found[0].dropFirst(prefix.count)) else {
                throw .badParameter(name)
            }
            return text
        }

        let version = try value("v")
        guard version.isExactly("1") else { throw .unknownVersion(version) }
        let id = try value("id")
        guard id.isID("pr_") else { throw .badParameter("id") }
        guard let secret = Base64URL.decode(try value("secret")), secret.count == 32 else {
            throw .badParameter("secret")
        }
        let owner = try value("owner")
        guard owner.isHex(16) else { throw .badParameter("owner") }
        let end = try value("exp")
        // Digits only, so that one time has one text.
        guard let expiresAt = Int64(end), String(expiresAt).isExactly(end), expiresAt >= 0 else {
            throw .badParameter("exp")
        }
        // The address is shown to the owner, so it has to read as it is written.
        let hub = try value("hub")
        guard !hub.isBlank, hub.isPlainLine else { throw .badParameter("hub") }
        return PairingOffer(
            id: id, secret: secret, ownerFingerprint: owner, expiresAt: UnixMs(rawValue: expiresAt), hub: hub)
    }

    private static func percentDecoded(_ text: ArraySlice<UInt8>) -> String? {
        var out: [UInt8] = []
        var rest = text
        while let byte = rest.popFirst() {
            guard byte == UInt8(ascii: "%") else {
                out.append(byte)
                continue
            }
            guard let high = rest.popFirst().flatMap(hexDigit), let low = rest.popFirst().flatMap(hexDigit) else {
                return nil
            }
            out.append(high << 4 | low)
        }
        return String(validating: out, as: UTF8.self)
    }
}

extension PairingClaim {
    /// Refuses what a hub would refuse. Call it before the keys sign: the decide key's signature
    /// costs the owner a presence prompt.
    public static func checkForm(
        pairing id: String, name: String, model: String, keys: DevicePublicKeys
    ) throws(Refusal) {
        guard id.isID("pr_") else { throw .malformed("not a pairing id") }
        guard !name.isBlank, name.unicodeScalars.count <= longestName, name.isPlainLine else {
            throw .malformed("the device name is empty, too long or not one plain line")
        }
        guard model.isPlainLine else { throw .malformed("the model is not one plain line") }
        try keys.check()
    }
}

extension DevicePublicKeys {
    /// Three good P-256 keys, and a decide key that is not the auth key.
    func check() throws(Refusal) {
        for key in [auth, decide] + (kem.map { [$0] } ?? []) {
            guard key.algorithm == .p256, key.isWellFormed else { throw .malformed("a device key is not P-256") }
        }
        guard !auth.isExactly(decide) else { throw .malformed("the auth key and the decide key are the same") }
    }
}

enum KeyCheckWordsImplementation {
    /// SHA-256 of `bip39-english.txt`, the English list of BIP-39.
    static let listDigest = "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"

    static func words(for keys: DevicePublicKeys) throws -> [String] {
        try keys.check()
        let digest = Array(SHA256.hash(data: Data(input(for: keys).utf8)))
        let list = try list.get()
        // The first 66 bits as six big-endian numbers of 11 bits.
        return (0..<6).map { word in
            let index = (0..<11).reduce(0) { index, offset in
                let bit = word * 11 + offset
                return index << 1 | Int(digest[bit / 8] >> (7 - bit % 8) & 1)
            }
            return list[index]
        }
    }

    static func input(for keys: DevicePublicKeys) -> String {
        [
            "cylinder-pair-words/1", keys.auth.description, keys.decide.description, keys.kem?.description ?? "",
        ].joined(separator: "\n")
    }

    /// A list with another word in it could show words that match although the keys do not.
    private static let list = Result {
        guard let file = Bundle.module.url(forResource: "bip39-english", withExtension: "txt") else {
            throw CocoaError(.fileNoSuchFile)
        }
        return try read(Data(contentsOf: file))
    }

    static func read(_ data: Data) throws(Refusal) -> [String] {
        guard Hex.encode(Data(SHA256.hash(data: data))) == listDigest else {
            throw .malformed("the word list is not the one of BIP-39")
        }
        return String(decoding: data, as: UTF8.self).split(separator: "\n").map(String.init)
    }
}

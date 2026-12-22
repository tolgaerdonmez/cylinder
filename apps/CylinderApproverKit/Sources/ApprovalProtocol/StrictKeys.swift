// Key strings and signatures as strictly as the box's code reads them (`keys.rs`).
import CryptoKit
import Foundation

extension PublicKey {
    func isExactly(_ other: PublicKey) -> Bool { description.isExactly(other.description) }

    /// The one text of a key that is on its curve and can be relied on. CryptoKit does not tell
    /// when an ed25519 key is no point; such a key passes here and then verifies nothing.
    public var isWellFormed: Bool {
        guard let algorithm, let raw = rawBytes,
            "\(algorithm.rawValue):\(Base64URL.encode(raw))".isExactly(description)
        else { return false }
        switch algorithm {
        case .p256: return raw.first == 4 && (try? P256.Signing.PublicKey(x963Representation: raw)) != nil
        case .ed25519: return !Self.isSmallOrder(raw)
        }
    }

    /// Like the box: a key or signature that is not well formed never verifies. Under a small-order
    /// ed25519 key CryptoKit accepts one signature for every message.
    func strictlyVerifies(_ signature: Data, over message: Data) -> Bool {
        guard isWellFormed, let raw = rawBytes, signature.count == 64 else { return false }
        switch algorithm {
        case .p256:
            guard let key = try? P256.Signing.PublicKey(x963Representation: raw),
                let ecdsa = try? P256.Signing.ECDSASignature(rawRepresentation: signature)
            else { return false }
            return key.isValidSignature(ecdsa, for: message)
        case .ed25519:
            guard !Self.isSmallOrder(signature.prefix(32)),
                let key = try? Curve25519.Signing.PublicKey(rawRepresentation: raw)
            else { return false }
            return key.isValidSignature(signature, for: message)
        case nil:
            return false
        }
    }

    /// Whether 32 bytes encode one of the eight points of small order, in any of their spellings.
    private static func isSmallOrder(_ point: Data) -> Bool {
        var y = [UInt8](point)
        y[31] &= 0x7F  // the sign of x
        return smallOrderY.contains(y)
    }

    private static let smallOrderY: Set<[UInt8]> = {
        let zeros = [UInt8](repeating: 0, count: 31)
        let ones = [UInt8](repeating: 0xFF, count: 30) + [0x7F]
        return [
            [0] + zeros, [1] + zeros,  // 0 and 1
            [0xEC] + ones, [0xED] + ones, [0xEE] + ones,  // -1, and 0 and 1 again, unreduced
            [
                0x26, 0xE8, 0x95, 0x8F, 0xC2, 0xB2, 0x27, 0xB0, 0x45, 0xC3, 0xF4, 0x89, 0xF2, 0xEF, 0x98, 0xF0,
                0xD5, 0xDF, 0xAC, 0x05, 0xD3, 0xC6, 0x33, 0x39, 0xB1, 0x38, 0x02, 0x88, 0x6D, 0x53, 0xFC, 0x05,
            ],
            [
                0xC7, 0x17, 0x6A, 0x70, 0x3D, 0x4D, 0xD8, 0x4F, 0xBA, 0x3C, 0x0B, 0x76, 0x0D, 0x10, 0x67, 0x0F,
                0x2A, 0x20, 0x53, 0xFA, 0x2C, 0x39, 0xCC, 0xC6, 0x4E, 0xC7, 0xFD, 0x77, 0x92, 0xAC, 0x03, 0x7A,
            ],
        ]
    }()
}

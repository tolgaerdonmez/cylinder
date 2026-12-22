// Whether 32 bytes are a point of the ed25519 curve. CryptoKit takes any 32 bytes as a key and only
// fails later, when it verifies; the box's code refuses a roster that lists such a key. Works on
// public keys only, so it does not need constant time.
import Foundation

enum CurvePoint {
    /// `y` is on the curve when `x² = (y² - 1) / (d·y² + 1)` has a solution, with
    /// `d = -121665 / 121666`. A quotient is a square exactly when the product is one, so this
    /// asks whether `(y² - 1) · (121666 - 121665·y²) · 121666` is a square.
    static func isOnCurve(_ encoded: Data) -> Bool {
        guard encoded.count == 32 else { return false }
        var bytes = [UInt8](encoded)
        bytes[31] &= 0x7F  // the sign of x
        let y = Field(littleEndian: bytes)
        let square = y * y
        let top = square + .minusOne
        let bottom = Field(121_666) + .minusOne * Field(121_665) * square
        return (top * bottom * Field(121_666)).isSquare
    }
}

/// A number modulo p = 2^255 - 19, as any of its representatives below 2^256.
private struct Field {
    /// Least significant first.
    var limbs: [UInt64]

    /// p - 1.
    static let minusOne = Field(limbs: [0xFFFF_FFFF_FFFF_FFEC, .max, .max, 0x7FFF_FFFF_FFFF_FFFF])

    private init(limbs: [UInt64]) { self.limbs = limbs }

    init(_ small: UInt64) { limbs = [small, 0, 0, 0] }

    init(littleEndian bytes: [UInt8]) {
        limbs = (0..<4).map { limb in
            (0..<8).reduce(0) { $0 | UInt64(bytes[limb * 8 + $1]) << UInt64($1 * 8) }
        }
    }

    /// Adds `carry · 2^256`, which is `carry · 38` modulo p, until nothing is carried.
    private mutating func fold(_ carry: UInt64) {
        var carry = carry
        while carry != 0 {
            var add = carry * 38
            carry = 0
            for index in 0..<4 {
                let (sum, overflow) = limbs[index].addingReportingOverflow(add)
                limbs[index] = sum
                add = overflow ? 1 : 0
            }
            carry = add
        }
    }

    static func + (a: Field, b: Field) -> Field {
        var result = a
        var carry: UInt64 = 0
        for index in 0..<4 {
            let (first, one) = a.limbs[index].addingReportingOverflow(b.limbs[index])
            let (second, two) = first.addingReportingOverflow(carry)
            result.limbs[index] = second
            carry = (one ? 1 : 0) + (two ? 1 : 0)
        }
        result.fold(carry)
        return result
    }

    /// `a · b + c + d`, which always fits two words.
    private static func multiply(_ a: UInt64, _ b: UInt64, _ c: UInt64, _ d: UInt64) -> (high: UInt64, low: UInt64) {
        var (high, low) = a.multipliedFullWidth(by: b)
        for more in [c, d] {
            let (sum, overflow) = low.addingReportingOverflow(more)
            low = sum
            if overflow { high += 1 }
        }
        return (high, low)
    }

    static func * (a: Field, b: Field) -> Field {
        var product = [UInt64](repeating: 0, count: 8)
        for i in 0..<4 {
            var carry: UInt64 = 0
            for j in 0..<4 {
                (carry, product[i + j]) = multiply(a.limbs[i], b.limbs[j], product[i + j], carry)
            }
            product[i + 4] = carry
        }
        var result = Field(0)
        var carry: UInt64 = 0
        for index in 0..<4 {
            (carry, result.limbs[index]) = multiply(product[index + 4], 38, product[index], carry)
        }
        result.fold(carry)
        return result
    }

    /// Euler's criterion: `self` to the power (p - 1) / 2 = 2^254 - 10 is 1. Zero does not count.
    var isSquare: Bool {
        // 2^254 - 10 has the bits 253 to 4 set, then 0110.
        var power = Field(1)
        for bit in (0..<254).reversed() {
            power = power * power
            if bit >= 4 || bit == 2 || bit == 1 { power = power * self }
        }
        let ones: [[UInt64]] = [
            [1, 0, 0, 0],
            [0xFFFF_FFFF_FFFF_FFEE, .max, .max, 0x7FFF_FFFF_FFFF_FFFF],  // p + 1
            [0xFFFF_FFFF_FFFF_FFDB, .max, .max, .max],  // 2p + 1
        ]
        return ones.contains(power.limbs)
    }
}

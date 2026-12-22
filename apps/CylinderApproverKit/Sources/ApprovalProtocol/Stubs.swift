// Placeholders behind API.swift. Step 2 (ApprovalProtocol) replaces every one of them with the
// real code in its own file and deletes this file. Each fails safe: nothing verifies, nothing can
// be approved.
import Foundation

enum VerifierImplementation {
    static func roster(
        _ signed: SignedObject, owner: PublicKey, heldVersion: Int?
    ) throws(RosterRefusal) -> VerifiedRoster {
        throw .unreadable
    }

    static func request(_ signed: SignedObject, expectedID: String, roster: VerifiedRoster) -> CheckedRequest {
        CheckedRequest(signed: signed, body: signed.body ?? Data(), request: nil, trust: .unverified(.unreadable))
    }
}

enum DecisionImplementation {
    static func approve(
        _ checked: CheckedRequest, device: String, at time: UnixMs, constraints: DecisionConstraints?, note: String?
    ) throws(DecisionRefusal) -> Decision {
        throw .notApprovable
    }

    static func deny(
        _ checked: CheckedRequest, requestID: String, box: String, device: String, at time: UnixMs, note: String?
    ) throws(DecisionRefusal) -> Decision {
        Decision(
            request: requestID, requestDigest: checked.digest, box: box, decision: .deny, device: device,
            decidedAt: time, constraints: nil, note: note)
    }
}

enum PairingOfferImplementation {
    static func parse(_ link: String) throws(PairingOfferError) -> PairingOffer { throw .notAPairingLink }
}

enum KeyCheckWordsImplementation {
    static func words(for keys: DevicePublicKeys) throws -> [String] { throw NotBuiltYet("the six key-check words") }
}

enum AgentTextImplementation {
    /// Good enough for fixtures. Step 2 writes the full rules and their tests.
    static func display(_ raw: String) -> String {
        raw.unicodeScalars.map { scalar in
            switch scalar.properties.generalCategory {
            case .control, .format, .lineSeparator, .paragraphSeparator: " "
            default: String(scalar)
            }
        }.joined()
    }
}

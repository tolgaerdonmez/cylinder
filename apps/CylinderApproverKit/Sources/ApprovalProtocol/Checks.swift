// The checks that decide whether a signed object counts, in the order of the box's code
// (`check.rs`): find the signer among the keys that are trusted, verify, and only then read.
import CryptoKit
import Foundation

/// Why a signed object does not count. `code` is the name the contract's test vectors use.
public enum Refusal: Error, Hashable, Sendable {
    case malformed(String)
    /// `nil`: a version that is not even an integer.
    case unsupportedVersion(Int64?)
    case unsupportedKind(String)
    case signature
    /// Not the pinned owner key.
    case owner
    case stale(held: Int, offered: Int)
    /// No box with this key, or the body names another box.
    case box
    /// No device with this key, or the body names another device.
    case device
    /// The auth key signed an `approve`.
    case presence
    case request
    case digest
    case tier
    case decided
    case expired
    case time
    case constraints
    /// Only a denial can be held longer.
    case hold
    case replayed
    /// The claim was not made with the secret of the offer.
    case mac

    public var code: String {
        switch self {
        case .malformed: "malformed"
        case .unsupportedVersion, .unsupportedKind: "unsupported_version"
        case .signature: "signature"
        case .owner: "owner"
        case .stale: "stale"
        case .box: "box"
        case .device: "device"
        case .presence: "presence"
        case .request: "request"
        case .digest: "digest"
        case .tier: "tier"
        case .decided: "decided"
        case .expired: "expired"
        case .time: "time"
        case .constraints: "constraints"
        case .hold: "hold"
        case .replayed: "replayed"
        case .mac: "mac"
        }
    }
}

extension SignedObject {
    /// The body bytes, when `key` made the signature for this domain.
    func verifiedBody(by key: PublicKey, as domain: SigningDomain) throws(Refusal) -> Data {
        guard self.key.isExactly(key) else { throw .signature }
        guard let body = Base64URL.decode(bodyB64) else { throw .malformed("`body_b64` is not base64url") }
        guard let signature = Base64URL.decode(sig),
            key.verifies(signature, over: domain.message(for: body))
        else { throw .signature }
        return body
    }

    func open<Body: SignedBody>(_ type: Body.Type, by key: PublicKey) throws(Refusal) -> Body {
        try Body.parse(try verifiedBody(by: key, as: Body.domain))
    }
}

// MARK: - Roster and request

enum VerifierImplementation {
    static func acceptRoster(
        _ signed: SignedObject, owner: PublicKey, heldVersion: Int?
    ) throws(Refusal) -> VerifiedRoster {
        guard signed.key.isExactly(owner) else { throw .owner }
        let roster = try signed.open(Roster.self, by: owner)
        guard roster.ownerKey.isExactly(owner) else { throw .owner }
        if let heldVersion, roster.version <= heldVersion {
            throw .stale(held: heldVersion, offered: roster.version)
        }
        return VerifiedRoster(signed: signed, roster: roster)
    }

    static func roster(
        _ signed: SignedObject, owner: PublicKey, heldVersion: Int?
    ) throws(RosterRefusal) -> VerifiedRoster {
        do {
            return try acceptRoster(signed, owner: owner, heldVersion: heldVersion)
        } catch {
            switch error {
            case .owner, .signature: throw .notTheOwner
            case .stale(let held, let offered): throw .notNewer(held: held, offered: offered)
            case .unsupportedVersion(let version?): throw .unknownVersion(Int(version))
            default: throw .unreadable
            }
        }
    }

    static func request(_ signed: SignedObject, expectedID: String, roster: VerifiedRoster) -> CheckedRequest {
        guard let body = Base64URL.decode(signed.bodyB64) else {
            return CheckedRequest(signed: signed, body: Data(), request: nil, trust: .unverified(.unreadable))
        }
        // Read before the check, so that a request that fails it can be shown as such and denied.
        let request: ApprovalRequest?
        do throws(Refusal) {
            request = try ApprovalRequest.parse(body)
        } catch {
            switch error {
            case .unsupportedVersion, .unsupportedKind: request = try? ApprovalRequest.parseNewer(body)
            default: request = nil
            }
        }
        return CheckedRequest(
            signed: signed, body: body, request: request,
            trust: trust(signed, request, expectedID: expectedID, roster: roster.roster))
    }

    private static func trust(
        _ signed: SignedObject, _ request: ApprovalRequest?, expectedID: String, roster: Roster
    ) -> RequestTrust {
        guard let request else { return .unverified(.unreadable) }
        guard let box = roster.boxes.first(where: { $0.name.isExactly(request.box) }) else {
            return .unverified(.unknownBox(request.box))
        }
        guard signed.key.isExactly(box.key) else { return .unverified(.wrongKey(box: box.name)) }
        guard (try? signed.verifiedBody(by: box.key, as: .request)) != nil else { return .unverified(.badSignature) }
        guard request.id.isExactly(expectedID) else {
            return .unverified(.otherRequest(expected: expectedID, signed: request.id))
        }
        return .verified(box: box)
    }
}

// MARK: - Decision, command and claim

/// The box's and the hub's side of the checks. The apps need the first one to verify a stored
/// decision (`resolution.signed`); the fake hub needs all of them.
extension Verifier {
    /// A device clock may be off by this much.
    public static let allowedSkewMs: Int64 = 600_000

    /// Whether a decision counts for `checked` on the box named `box` (contract 4.2).
    public static func decision(
        _ signed: SignedObject, for checked: CheckedRequest, box: String, roster: VerifiedRoster, isPending: Bool,
        now: UnixMs
    ) throws(Refusal) -> Decision {
        let isOwner = signed.key.isExactly(roster.roster.ownerKey)
        let device = isOwner ? nil : try signer(signed, roster)
        let decision = try signed.open(Decision.self, by: signed.key)

        guard decision.device.isExactly(device?.id ?? "owner") else { throw .device }
        if decision.decision == .approve, let device, !signed.key.isExactly(device.decideKey) { throw .presence }
        guard case .verified = checked.trust, let request = checked.request, decision.box.isExactly(box),
            request.box.isExactly(box)
        else { throw .box }
        guard decision.request.isExactly(request.id) else { throw .request }
        guard decision.requestDigest.description.isExactly(checked.digest.description) else { throw .digest }
        if let device, !device.mayDecide(request.tier) { throw .tier }
        guard isPending else { throw .decided }
        guard now < request.expiresAt else { throw .expired }
        guard decision.decidedAt.rawValue >= request.createdAt.rawValue - allowedSkewMs,
            decision.decidedAt.rawValue <= request.expiresAt.rawValue.addingClamped(allowedSkewMs)
        else { throw .time }
        if let constraints = decision.constraints, !constraints.fit(request) { throw .constraints }
        return decision
    }

    /// Whether a command counts on the box named `box` (contract 4.3). `wasHandled` is asked only
    /// about a command with a good signature.
    public static func command(
        _ signed: SignedObject, box: String, roster: VerifiedRoster, now: UnixMs, wasHandled: (String) -> Bool
    ) throws(Refusal) -> Command {
        let device = try signer(signed, roster)
        let command = try signed.open(Command.self, by: signed.key)
        guard command.device.isExactly(device.id) else { throw .device }
        guard command.box.isExactly(box) else { throw .box }
        guard !wasHandled(command.id) else { throw .replayed }
        guard now < command.expiresAt else { throw .expired }
        return command
    }

    /// Whether a command about a decision, which passed the check above, counts for `checked`, whose
    /// decision `held` its box holds or has yet to fetch. Whether its time is over is the box's to say.
    public static func command(
        _ command: Command, about held: SignedObject, for checked: CheckedRequest, roster: VerifiedRoster
    ) throws(Refusal) {
        guard let about = command.about else { throw .malformed("the command is not about a decision") }
        guard let request = checked.request, request.box.isExactly(command.box) else { throw .box }
        guard about.request.isExactly(request.id) else { throw .request }
        guard roster.roster.device(id: command.device)?.mayDecide(request.tier) ?? false else { throw .tier }
        guard let body = held.body, about.digest.isExactly(DecisionRef.digest(ofBody: body)) else { throw .digest }
        if command.command.isExactly(Command.holdsLonger) {
            guard try Decision.parse(body).decision == .deny else { throw .hold }
        }
    }

    /// Whether a claim was made from the offer with this id and secret (contract 5.3).
    public static func claim(
        _ claim: PairingClaim, pairing id: String, secret: Data, allowNoPresence: Bool = false
    ) throws(Refusal) {
        guard claim.v == 1 else { throw .unsupportedVersion(Int64(claim.v)) }
        // An absent key, `null` and the empty string mean the same.
        let kem = claim.kemKey.flatMap { $0.description.isEmpty ? nil : $0 }
        let keys = DevicePublicKeys(auth: claim.authKey, decide: claim.decideKey, kem: kem)
        try PairingClaim.checkForm(pairing: id, name: claim.name, model: claim.model, keys: keys)
        guard [DevicePresence.biometry, .passcode, .absent].contains(where: claim.presence.rawValue.isSame),
            [DevicePlatform.ios, .macos].contains(where: claim.platform.rawValue.isSame)
        else { throw .malformed("unknown `presence` or `platform`") }

        let bytes = PairingClaim.claimBytes(
            id: id, keys: keys, presence: claim.presence, platform: claim.platform, name: claim.name)
        guard let mac = Base64URL.decode(claim.mac),
            HMAC<SHA256>.isValidAuthenticationCode(mac, authenticating: bytes, using: SymmetricKey(data: secret))
        else { throw .mac }
        let message = SigningDomain.pairingClaim.message(for: bytes)
        for (key, text) in [(claim.authKey, claim.authSig), (claim.decideKey, claim.decideSig)] {
            guard let signature = Base64URL.decode(text), key.verifies(signature, over: message)
            else { throw .signature }
        }
        if claim.platform == .macos, claim.presence == .absent, !allowNoPresence { throw .presence }
    }

    private static func signer(_ signed: SignedObject, _ roster: VerifiedRoster) throws(Refusal) -> RosterDevice {
        guard
            let device = roster.roster.devices.first(where: {
                signed.key.isExactly($0.decideKey) || signed.key.isExactly($0.authKey)
            })
        else { throw .device }
        return device
    }
}

extension String {
    fileprivate func isSame(_ code: some OpenCode) -> Bool { isExactly(code.rawValue) }
}

extension Int64 {
    fileprivate func addingClamped(_ other: Int64) -> Int64 {
        let (sum, overflow) = addingReportingOverflow(other)
        return overflow ? .max : sum
    }
}

extension RosterDevice {
    /// Whether the roster lets this device decide requests of `tier`. For `strong` its decide key
    /// must need a person, whatever its tiers say.
    public func mayDecide(_ tier: Tier) -> Bool {
        tiers.contains(tier) && (tier != .strong || presence != .absent)
    }
}

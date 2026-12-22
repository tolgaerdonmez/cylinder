// Builds the body of a decision from a checked request.
import Foundation

enum DecisionImplementation {
    static func approve(
        _ checked: CheckedRequest, device: String, at time: UnixMs, constraints: DecisionConstraints?, note: String?
    ) throws(DecisionRefusal) -> Decision {
        guard checked.isApprovable, let request = checked.request else { throw .notApprovable }
        if let constraints {
            guard constraints.fitScope(request) else { throw .scopeNotOffered }
            guard constraints.fitCapabilities(request) else { throw .capabilitiesNotOffered }
            guard constraints.fit(request) else { throw .maxTtlOutOfRange }
        }
        return Decision(
            request: request.id, requestDigest: checked.digest, box: request.box, decision: .approve, device: device,
            decidedAt: time, constraints: constraints, note: try checkedNote(note))
    }

    static func deny(
        _ checked: CheckedRequest, requestID: String, box: String, device: String, at time: UnixMs, note: String?
    ) throws(DecisionRefusal) -> Decision {
        Decision(
            request: checked.request?.id ?? requestID, requestDigest: checked.digest,
            box: checked.request?.box ?? box, decision: .deny, device: device, decidedAt: time, constraints: nil,
            note: try checkedNote(note))
    }

    /// An empty note field is no note.
    private static func checkedNote(_ note: String?) throws(DecisionRefusal) -> String? {
        guard let note else { return nil }
        guard Decision.isGoodNote(note) else { throw .badNote }
        return note.isBlank ? nil : note
    }
}

extension DecisionConstraints {
    /// They may only shorten what was asked for, and name only a scope that was offered.
    func fit(_ request: ApprovalRequest) -> Bool {
        guard let subject = request.subject else { return false }
        return maxTtlMs.map { $0 >= Self.shortestMaxTtlMs && $0 <= subject.maxTtlMs } ?? true && fitScope(request)
            && fitCapabilities(request)
    }

    fileprivate func fitCapabilities(_ request: ApprovalRequest) -> Bool {
        guard let capabilities else { return true }
        guard let offer = request.subject?.partial else { return false }
        return offer.takes(capabilities, of: request.prompt.capabilities.map(\.capability))
    }

    fileprivate func fitScope(_ request: ApprovalRequest) -> Bool {
        scope.map { request.subject?.offers($0) ?? false } ?? true
    }
}

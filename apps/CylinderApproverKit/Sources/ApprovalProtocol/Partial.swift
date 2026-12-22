// Approving a request in part (contract 1.11): what can be picked, what comes along, and whether a
// list fits. The box has the same rules in `partial.rs`. Strings are compared byte by byte.
import Foundation

/// `subject.partial`: the request can be approved in part.
public struct PartialOffer: Codable, Hashable, Sendable {
    /// Capabilities of the request that are allowed exactly when another one of their resource is.
    /// Read this list, never guess it from a name.
    public let required: [String]
    public init(required: [String]) { self.required = required }

    /// Whether a decision may allow exactly `allowed` of a request for `all`.
    func takes(_ allowed: [String], of all: [String]) -> Bool {
        guard !allowed.isEmpty,
            allowed.indices.allSatisfy({
                all.has(allowed[$0]) && !Array(allowed[..<$0]).has(allowed[$0])
            })
        else { return false }
        return required.allSatisfy { allowed.has($0) == hasCompanion($0, in: allowed) }
    }

    /// Whether the offer itself fits what the request asks for.
    func fits(_ all: [String]) -> Bool {
        required.allSatisfy { all.has($0) && hasCompanion($0, in: all) }
    }

    /// Whether `capabilities` has one of the same resource that does not itself only come along.
    fileprivate func hasCompanion(_ one: String, in capabilities: [String]) -> Bool {
        capabilities.contains { Self.resource($0).elementsEqual(Self.resource(one)) && !required.has($0) }
    }

    /// Everything before the last `#`.
    private static func resource(_ capability: String) -> Substring.UTF8View {
        let bytes = capability[...].utf8
        return bytes.lastIndex(of: UInt8(ascii: "#")).map { capability[..<$0].utf8 } ?? bytes
    }
}

/// What the owner may pick on one verified request, as positions in `prompt.capabilities`. Only
/// `ApprovalRequest.partialChoice` makes one, from the parsed body.
public struct PartialChoice: Hashable, Sendable {
    /// Each of these is allowed or refused by itself.
    public let pickable: Set<Int>
    /// These come along with a pick of the same resource, and go with the last one. No switches.
    public let included: Set<Int>
    private let offer: PartialOffer
    private let names: [String]
    private let isUserMode: Bool

    fileprivate init(_ offer: PartialOffer, _ request: ApprovalRequest) {
        self.offer = offer
        names = request.prompt.capabilities.map(\.capability)
        isUserMode = request.subject?.mode == "user"
        included = Set(names.indices.filter { [names] in offer.required.has(names[$0]) })
        pickable = Set(names.indices).subtracting(included)
    }

    /// The positions with the same capability. A decision names it once, so they go together.
    public func same(as position: Int) -> Set<Int> {
        guard names.indices.contains(position) else { return [] }
        return Set(names.indices.filter { names[$0].isExactly(names[position]) })
    }

    /// What a yes with these picks allows, the ones that come along included.
    public func allowed(by picks: Set<Int>) -> Set<Int> {
        let picks = picks.intersection(pickable).reduce(into: Set<Int>()) { $0.formUnion(same(as: $1)) }
        let picked = picks.map { names[$0] }
        return picks.union(included.filter { offer.hasCompanion(names[$0], in: picked) })
    }

    /// What it refuses.
    public func refused(by picks: Set<Int>) -> Set<Int> { Set(names.indices).subtracting(allowed(by: picks)) }

    /// Whether the GitHub work of the grant will appear under the name of the box's App instead of
    /// the owner's: some GitHub access is refused, some is left, and it was asked for in `user` mode
    /// (contract 4.2).
    public func worksAsApp(with picks: Set<Int>) -> Bool {
        let isGitHub = { (position: Int) in names[position].utf8.starts(with: "github:".utf8) }
        return isUserMode && refused(by: picks).contains(where: isGitHub) && allowed(by: picks).contains(where: isGitHub)
    }

    /// `constraints.capabilities` for these picks: `nil` when nothing is refused.
    public func list(for picks: Set<Int>) -> [String]? {
        if refused(by: picks).isEmpty { return nil }
        var list: [String] = []
        for position in allowed(by: picks).sorted() where !list.has(names[position]) { list.append(names[position]) }
        return list
    }
}

extension ApprovalRequest {
    /// `nil`: the box takes all or nothing.
    public var partialChoice: PartialChoice? { subject?.partial.map { PartialChoice($0, self) } }

    /// What `decision` allows, as positions. Everything for an approval without a list, nothing for a
    /// denial.
    public func allowed(by decision: Decision) -> Set<Int> {
        guard decision.decision == .approve else { return [] }
        let all = prompt.capabilities.map(\.capability)
        guard let list = decision.constraints?.capabilities else { return Set(all.indices) }
        return Set(all.indices.filter { list.has(all[$0]) })
    }
}

extension [String] {
    fileprivate func has(_ one: String) -> Bool { contains { $0.isExactly(one) } }
}

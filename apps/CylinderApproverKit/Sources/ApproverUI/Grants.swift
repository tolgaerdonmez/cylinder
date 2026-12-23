// Facts about grants that the lists of both apps show.
import ApprovalProtocol
import ApproverCore

/// Why a grant exists, in the agent's words: from the signed request where that is at hand, otherwise as
/// the hub reports it.
struct GrantReason: Equatable {
    let explanation: AgentExplanation
    let isSigned: Bool

    init?(_ grant: GrantModel, _ earlier: [EarlierRequestModel]) {
        let request = grant.request(in: earlier)
        guard let explanation = request?.content?.explanation ?? grant.explanation else { return nil }
        self.explanation = explanation
        isSigned = request != nil
    }

    var signature: String {
        isSigned ? "Written by the agent, in the request it made." : "Written by the agent. Nobody has checked it."
    }
}

extension GrantModel {
    /// The approved request behind it. With `content` only when its bytes verify, so also only then
    /// found here. Grant ids are unique per box only.
    func request(in earlier: [EarlierRequestModel]) -> EarlierRequestModel? {
        earlier.first {
            $0.resolution.state == .approved && $0.box == id.box && $0.content?.grant?.grant == id.id
        }
    }

    static func strongFirst(_ grants: [GrantModel]) -> [GrantModel] {
        grants.filter { $0.tier == .strong } + grants.filter { $0.tier != .strong }
    }

    /// Each grant right after the one it was made from, where that is in the list too.
    static func underTheirParents(_ grants: [GrantModel]) -> [(grant: GrantModel, isUnder: Bool)] {
        let ids = Set(grants.map(\.id))
        // A parent that names itself, or two that name each other, must not make a grant vanish.
        var shown: Set<GrantRef> = []
        var rows: [(grant: GrantModel, isUnder: Bool)] = []
        func add(_ grant: GrantModel, isUnder: Bool) {
            guard shown.insert(grant.id).inserted else { return }
            rows.append((grant, isUnder))
            for child in grants where child.parent == grant.id { add(child, isUnder: true) }
        }
        for grant in grants where grant.parent.map({ !ids.contains($0) }) ?? true { add(grant, isUnder: false) }
        for grant in grants { add(grant, isUnder: false) }
        return rows
    }
}

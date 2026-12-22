import Foundation
import Testing

@testable import ApprovalProtocol

@Suite struct ScopeTests {
    // MARK: The command

    private func shown(_ arguments: String...) -> String { AgentCommand(arguments).text }

    @Test func argumentsKeepTheirBorders() {
        #expect(shown("rm", "a b") == "rm 'a b'")
        #expect(shown("rm", "a", "b") == "rm a b")
        #expect(shown("rm", "a  b ") == "rm 'a  b '")
        #expect(shown("printf", "", "x") == "printf '' x")
        #expect(shown("git", "push", "--force") == "git push --force")
        #expect(shown("a", "x' 'y") == #"a 'x'\'' '\''y'"#)
        #expect(shown("sh", "-c", "a;b|$c") == "sh -c 'a;b|$c'")
        #expect(AgentCommand(["rm", "a b"]).arguments == ["rm", "'a b'"])
    }

    @Test func whatCannotBeSeenIsAnEscape() {
        #expect(shown("a", "b\u{200B}c") == "a \u{2066}$'b\\u200bc'\u{2069}")
        // The same characters typed out are no escape.
        #expect(shown("a", #"b\u200bc"#) == #"a 'b\u200bc'"#)
        #expect(shown("a", "\u{200B}\\'") == "a \u{2066}$'\\u200b\\\\\\''\u{2069}")
        // From a hub, which nobody checked.
        #expect(shown("a", "b\nc") == #"a $'b\u000ac'"#)
        for hidden in ["\u{A0}", "\u{3000}", "\u{202E}", "\u{2028}", "\u{3164}", "\u{2800}", "\u{E0041}", "\u{FEFF}", "\u{301}"] {
            #expect(shown(hidden).contains("\\"), "\(hidden.unicodeScalars.first!.value)")
        }
        #expect(shown("a", "e" + String(repeating: "\u{301}", count: 40)).contains(#"\u0301"#))
    }

    @Test func otherLettersStayReadableAndInPlace() {
        #expect(shown("a", "é") == "a \u{2066}'é'\u{2069}")
        #expect(shown("a", "إلى", "1") == "a \u{2066}'إلى'\u{2069} 1")
    }

    @Test func nothingIsShortenedAndNoTwoCommandsLookAlike() {
        let long = String(repeating: "x", count: 2000)
        #expect(shown(long) == long)
        let commands = [
            ["rm", "a b"], ["rm", "a", "b"], ["rm", "a", "", "b"], ["rm", "'a b'"], ["rm", "a\u{A0}b"], ["rm", "a  b"],
            ["rm", "$'a b'"], ["rm", #"a\u00a0b"#], ["rm a b"], ["rm", "a b "],
        ]
        #expect(Set(commands.map { AgentCommand($0).text }).count == commands.count)
    }

    // MARK: The scopes

    @Test func scopesOfALaterVersionAreNotOffered() {
        let subject = GrantSubject(
            grant: "g_1", profile: nil, repos: [], mode: "user", idleTtlMs: 1, maxTtlMs: 1,
            scopes: [.once, GrantScope(rawValue: "week")], onceTtlMs: 5)
        #expect(subject.offers(.once) && !subject.offers(.job))
    }

    @Test func aDecisionNamesOnlyAnOfferedScope() async throws {
        let file = try VectorSource.current.load("request-grant-job.json")
        let context = try #require(file["context"] as? JSON)
        func signed(_ value: Any?) throws -> SignedObject {
            try ContractJSON.decoder().decode(
                SignedObject.self, from: JSONSerialization.data(withJSONObject: #require(value as? JSON)))
        }
        func idOf(_ request: SignedObject) throws -> String {
            let body = try #require(request.body)
            return try #require(json(body)["id"] as? String)
        }
        let roster = try Verifier.roster(
            signed(context["roster"]), pinnedOwner: PublicKey(#require(context["owner_key"] as? String)),
            heldVersion: nil)
        let row = try #require((file["cases"] as? [JSON])?.first)
        let request = try signed(row["signed"])
        let id = try idOf(request)
        let checked = Verifier.request(request, expectedID: id, roster: roster)
        #expect(checked.request?.subject?.command == ["git", "push", "origin", "fix-empty-input"])
        for scope in [GrantScope.once, .job] {
            let decision = try Decision.approve(
                checked, device: "dv_1", at: 0, constraints: DecisionConstraints(scope: scope))
            let body = try json(ContractJSON.encoder().encode(decision))
            #expect(body["constraints"] as? [String: String] == ["scope": scope.rawValue])
        }
        #expect(throws: DecisionRefusal.scopeNotOffered) {
            try Decision.approve(
                checked, device: "dv_1", at: 0, constraints: DecisionConstraints(scope: GrantScope(rawValue: "week")))
        }

        let old = try VectorSource.current.load("decision-approve.json")
        let plain = try signed((old["context"] as? JSON)?["request"])
        let plainID = try idOf(plain)
        let other = Verifier.request(plain, expectedID: plainID, roster: roster)
        #expect(other.isApprovable && other.request?.subject?.scopes == nil)
        #expect(throws: DecisionRefusal.scopeNotOffered) {
            try Decision.approve(other, device: "dv_1", at: 0, constraints: DecisionConstraints(scope: .once))
        }
    }
}

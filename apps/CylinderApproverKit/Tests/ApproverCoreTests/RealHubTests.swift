#if os(macOS)
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import ApproverCore

/// The folder that `apps/scripts/real-hub.sh` prepared. Without it this suite does not run.
private let realBox = ProcessInfo.processInfo.environment["APPROVER_REAL_HUB"]

/// The whole way with the real `cy` and `cy-hub`. Only the keys and the owner's answers are made up.
@MainActor
@Suite(.serialized, .enabled(if: realBox != nil, "run apps/scripts/real-hub.sh"))
struct RealHubTests {
    private struct Asked: Decodable {
        let grant: String
        let request: String
    }

    /// Runs `cy --json` and gives its output, whatever it ends with.
    private func cy(_ arguments: String...) async throws -> Data {
        let process = try CyProcess(try #require(realBox) + "/cy", ["--json"] + arguments)
        var out = Data()
        for await line in process.lines { out += line }
        await process.ended()
        return out
    }

    private func ask(_ job: String) async throws -> Asked {
        let out = try await cy(
            "grant", job, "--profile", "deployer", "--what", "Deploy the shop", "--why", "You asked for the release")
        return try #require(
            try? JSONDecoder().decode(Asked.self, from: out), "\(String(decoding: out, as: UTF8.self))")
    }

    private func field(_ name: String, of grant: String) async throws -> String? {
        let shown = try await cy("grant", "show", grant)
        return (try JSONSerialization.jsonObject(with: shown) as? [String: Any])?[name] as? String
    }

    @Test func cancelledOffersAndUnknownNames() async throws {
        let admin = CyDeviceCommand(places: [try #require(realBox) + "/cy"])
        let adding = Task { await admin.addDevice() }
        await until("cy shows an offer") { if case .offer = admin.phase { true } else { false } }
        await admin.cancel()
        await adding.value
        #expect(admin.phase == .idle)
        for name in ["nobody", "--help"] {
            await admin.removeDevice(named: name)
            guard case .rejected(let reason) = admin.phase else {
                #expect(Bool(false), "\(admin.phase)")
                continue
            }
            #expect(reason.contains(name), "\(reason)")
        }
    }

    @Test func theWholeWay() async throws {
        let box = try #require(realBox)
        let folder = URL(filePath: box).appending(path: "app")
        let prompts = Prompts()
        let store = KeyStores.inMemory { (prompt) async throws(KeyError) in try await prompts.show(prompt) }
        let session = Session(
            SessionConfiguration(platform: .macos, deviceModel: "test", cacheDirectory: folder, keyStore: store),
            pace: Pace())
        await session.start()

        // Pair: this app is the device, and also the Mac that shows the code.
        let admin = CyDeviceCommand(places: [box + "/cy"])
        let adding = Task { await admin.addDevice() }
        await until("cy shows an offer") { if case .offer = admin.phase { true } else { false } }
        guard case .offer(let link, _) = admin.phase else { return #expect(Bool(false), "\(admin.phase)") }
        await session.pairing.open(link: link, source: .pasted)
        let pairing = Task { await session.pairing.accept(deviceName: "test mac", presence: .biometry) }
        var claimed: [String]?
        var shown: [String]?
        await until("both sides show the words") {
            if case .claimed(_, _, _, let words, _) = admin.phase { claimed = words }
            if case .keyCheck(let words, _, _) = session.pairing.phase { shown = words }
            return claimed != nil && shown != nil
        }
        #expect(claimed == shown)
        await adding.value
        await pairing.value
        #expect(session.pairing.phase == .paired)
        #expect(admin.phase == .confirmed(deviceID: try #require(session.link.deviceID)))
        session.setForeground(true)
        await until("the session is live") { session.connection == .live && session.grantsStore.asOf != nil }

        // Approve a strong request for a shorter time.
        let first = try await ask("w1")
        await until("it arrives by itself") { session.pending.requests.contains { $0.id == first.request } }
        let flow = try #require(session.decision(for: first.request) as? DecisionFlow)
        flow.setOnScreen(true)
        await until("it is loaded and the first second is over") { flow.isSettled }
        let request = try #require(flow.request)
        #expect(request.failure == nil && request.isDangerous && request.box == "mac")
        #expect(request.boxIsEnforced == false && !request.capabilitiesToConfirm.isEmpty)
        #expect(request.content?.explanation.what.description == "Deploy the shop")
        #expect(flow.readiness == .unconfirmed(request.capabilitiesToConfirm))
        prompts.forget()
        try await flow.tickAndApprove(ApprovalOptions(lifetime: .seconds(3600)))
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = flow.phase { true } else { false }
        }
        guard case .decidedHere(let receipt) = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        #expect(receipt.decision == .approve && receipt.grant == GrantRef(box: "mac", id: first.grant))
        #expect(prompts.reasons.count == 1)
        _ = try await cy("grant", "resume", first.grant)
        #expect(try await field("state", of: first.grant) == "active")

        // Deny one with a note, which the agent gets.
        let second = try await ask("w2")
        let other = try #require(session.decision(for: second.request) as? DecisionFlow)
        await until("it is loaded") { other.phase == .open }
        await other.deny(try #require(other.request), note: "use the reader profile")
        await until("the box confirmed", within: .seconds(60)) {
            if case .decidedHere = other.phase { true } else { false }
        }
        #expect(try await field("state", of: second.grant) == "denied")
        let waited = String(decoding: try await cy("grant", "wait", second.grant, "--timeout", "5s"), as: UTF8.self)
        #expect(waited.contains("use the reader profile"))
        #expect(prompts.reasons.count == 1)

        // End the grant.
        let ref = GrantRef(box: "mac", id: first.grant)
        await until("the grant is listed") { session.grants.grants.contains { $0.id == ref } }
        let grant = try #require(session.grants.grants.first { $0.id == ref })
        #expect(grant.tier == .strong && grant.explanation != nil && grant.deviceName == "test mac")
        let lifetime = try #require(grant.maxExpiresAt).timeIntervalSince(grant.createdAt)
        #expect(lifetime < 3700, "\(lifetime)")
        await session.grants.end(ref)
        await until("the box ended it", within: .seconds(60)) {
            session.grants.grants.first { $0.id == ref }?.ending == .ended
        }
        #expect(try await field("state", of: first.grant) == "ended")
        await session.activity.refresh()
        #expect(!session.activity.entries.isEmpty && !session.activity.days.isEmpty)

        // Remove the device: the hub says so, and the owner agrees.
        await admin.removeDevice(named: "test mac")
        #expect(admin.phase == .removed(name: "test mac"))
        await until("the app hears of it", within: .seconds(60)) { session.connection.saysDeviceWasRemoved }
        #expect(try await store.load() != nil)
        await session.forgetPairing()
        #expect(session.phase == .unpaired(.removedByOwner))
        #expect(try await store.load() == nil)
    }
}
#endif

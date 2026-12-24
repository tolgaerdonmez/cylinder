import ApprovalKeys
import ApprovalProtocol
import ApproverCore
@testable import ApproverUI
import FakeHub
import Foundation
import HubClient
import os
import SwiftUI

/// What to show: a session, and where in the app.
@MainActor
struct Shot {
    let session: any SessionProviding
    /// The request that is open, or on top.
    var requestID: String?
    /// The pages over the phone's deck. `nil`: the deck.
    var pages: [PhonePage]?
    var clock = ApproverClock { Content.now }

    static let names = [
        "requests", "quiet", "normal", "strong", "strong-ready", "strong-one-missing", "long", "forged", "unknown-kind",
        "elsewhere", "refused-before", "changed", "approved", "denied", "waiting-for-box", "not-delivered",
        "decided-elsewhere", "refused", "expired", "not-connected", "access", "grant", "grant-long", "activity", "machines",
        "settings", "settings-push", "settings-off", "offline", "removed", "new-device", "pairing", "paste", "offered", "words", "pairing-failed", "locked",
        "empty", "phone-cut-off", "earlier", "automatic", "in-part", "in-part-one", "in-part-read", "remembered", "job", "job-wide", "job-only", "job-old-hub", "job-approved", "job-grants", "by-orchestrator",
    ]

    /// `nil` for an unknown name.
    init?(_ name: String) {
        let two = Content.session(waiting: true)
        let fixtures = Content.fixtures
        func open(_ request: RequestModel, _ change: (FixtureDecision) -> Void = { _ in }) -> FixtureSession {
            if !two.fixturePending.requests.contains(where: { $0.id == request.id }) {
                two.fixturePending.requests.insert(request, at: 0)
            }
            if let decision = two.decision(for: request.id) as? FixtureDecision { change(decision) }
            return two
        }
        func tick(_ decision: FixtureDecision, _ count: Int) {
            for index in 0..<count { decision.confirm(index, true, of: decision.request!) }
        }
        var asked: String?, grant: GrantRef?
        func request(_ request: RequestModel, _ change: (FixtureDecision) -> Void = { _ in }) -> FixtureSession {
            asked = request.id
            return open(request, change)
        }

        switch name {
        case "requests": session = two
        case "phone-cut-off":
            session = Content.session(waiting: false)
            (session as? FixtureSession)?.phoneAccess = .unreachable(.other("no answer"))
        case "quiet": session = Content.session(waiting: false)
        case "job": session = request(fixtures.jobRequest)
        case "job-wide": session = request(fixtures.jobRequest) { $0.pick(.job, of: fixtures.jobRequest) }
        case "job-only": session = request(fixtures.jobOnlyRequest)
        case "job-old-hub": session = request(fixtures.jobRequestOnOldHub)
        case "job-approved":
            session = request(fixtures.jobRequest) {
                $0.phase = .decidedHere(
                    DecisionReceipt(
                        decision: .approve, at: Content.now, digest: fixtures.approvedReceipt.digest,
                        grant: nil, scope: .once))
            }
        case "job-grants":
            two.fixtureGrants.grants = [fixtures.grants[0]] + fixtures.jobGrants
            session = two
        case "by-orchestrator":
            session = request(Content.normal) {
                $0.phase = .decidedElsewhere(fixtures.approvedByOrchestrator, answerDropped: false)
            }
        case "empty": session = FixtureSession.empty(fixtures)
        case "normal": session = request(Content.normal)
        case "strong": session = request(Content.strong)
        case "strong-ready": session = request(Content.strong) { tick($0, 3) }
        case "strong-one-missing": session = request(Content.strong) { tick($0, 2) }
        case "long": session = request(fixtures.longRequest)
        case "forged": session = request(fixtures.unverifiedRequest)
        case "unknown-kind": session = request(fixtures.unknownKindRequest)
        case "elsewhere": session = request(fixtures.notDecidableRequest)
        case "refused-before": session = request(fixtures.refusedBeforeRequest)
        case "changed": session = request(Content.normal) { $0.notice = .changed }
        case "approved": session = request(Content.normal) { $0.phase = .decidedHere(fixtures.approvedReceipt) }
        case "denied": session = request(Content.strong) { $0.phase = .decidedHere(fixtures.deniedReceipt) }
        case "waiting-for-box":
            session = request(Content.strong) {
                $0.phase = .waitingForBox(fixtures.approvedReceipt, boxLastSeen: Content.ago(4))
            }
        case "not-delivered":
            session = request(Content.normal) { $0.phase = .notDelivered(.approve, .hubMachineSilent) }
        case "decided-elsewhere":
            session = request(Content.normal) {
                $0.phase = .decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false)
            }
        case "refused": session = request(Content.normal) { $0.phase = .refusedByBox(fixtures.boxRefusal) }
        case "in-part": session = request(fixtures.partialRequest)
        case "in-part-one": session = request(fixtures.partialRequest) { tick($0, 1) }
        case "in-part-read": session = request(fixtures.partialReadRequest) { $0.confirm(2, false, of: $0.request!) }
        case "remembered":
            session = request(Content.normal)
            two.fixturePresence.rememberedUntil = Content.now.addingTimeInterval(4 * 60)
        case "expired": session = request(Content.normal) { $0.phase = .expired }
        case "not-connected": session = request(Content.normal) { $0.isConnected = false }
        case "access": session = two
        case "grant":
            session = two
            grant = GrantRef(box: "harbor", id: "g_12cc")
        case "grant-long":
            two.fixtureGrants.grants = [Content.grantWithLongNames]
            session = two
            grant = Content.grantWithLongNames.id
        case "activity", "machines", "settings", "earlier", "automatic": session = two
        case "settings-push", "settings-off":
            two.fixturePush.reach = .on
            two.fixtureNotifications.isAllowed = name == "settings-push"
            session = two
        case "offline": session = FixtureSession.offline(.hubMachineSilent, fixtures)
        case "removed": session = FixtureSession.offline(.deviceRevoked, fixtures)
        case "new-device":
            two.fixtureRoster.notices = [fixtures.newDeviceNotice]
            session = two
        case "pairing", "paste", "offered", "words", "pairing-failed":
            let new = FixtureSession.unpaired(.fresh, fixtures)
            switch name {
            case "offered": new.fixturePairing.phase = .offered(fixtures.offer)
            case "words":
                new.fixturePairing.phase = .keyCheck(
                    words: Fixtures.words, ownerFingerprint: fixtures.offer.ownerFingerprint,
                    expiresAt: fixtures.offer.expiresAt)
            case "pairing-failed": new.fixturePairing.phase = .failed(.ownerMismatch)
            default: break
            }
            session = new
        case "locked":
            let locked = FixtureSession.empty(fixtures)
            locked.phase = .keysUnavailable(.keychain(-25_308))
            session = locked
        default: return nil
        }
        requestID = asked
        switch name {
        case "access", "job-grants": pages = []
        case "grant", "grant-long": pages = grant.map { [.grant($0)] }
        case "automatic": pages = [.automatic]
        case "earlier": pages = [.earlier]
        case "activity": pages = [.activity]
        case "machines": pages = [.machines]
        case "settings", "settings-push", "settings-off": pages = [.settings]
        default: break
        }
    }

    /// A real session on the fake hub, paired by itself. `index` opens the request at that place. `samples`:
    /// these wait as well. `isAsked`: Touch ID is up and stays.
    init(scene: FakeScene, index: Int?, samples: [(SampleRequest, Double)] = [], isAsked: Bool = false) async throws {
        let hub = FakeHubs.make(scene: scene), isPaired = OSAllocatedUnfairLock(initialState: false)
        #if os(macOS)
        let name = "studio"
        #else
        let name = "phone"
        #endif
        let folder = FileManager.default.temporaryDirectory.appending(path: "approver-gallery-\(UUID().uuidString)")
        let session = Sessions.live(
            SessionConfiguration(
                deviceModel: "gallery", cacheDirectory: folder,
                keyStore: KeyStores.inMemory { _ async throws(KeyError) in
                    while isAsked, isPaired.withLock({ $0 }) {
                        do { try await Task.sleep(for: .seconds(1)) } catch { throw .presenceCancelled }
                    }
                },
                transport: { _ in hub.transport }))
        self.session = session
        clock = .system
        await session.start()
        let offer = await hub.openPairing(hub: "https://mac.example-tailnet.ts.net:8443")
        await session.pairing.open(link: offer.link, source: .scanned)
        let accept = Task { await session.pairing.accept(deviceName: name, presence: .biometry) }
        while true {
            if case .keyCheck = session.pairing.phase { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        try await hub.confirmPairing(offer.id, tiers: [.word, .strong])
        await accept.value
        isPaired.withLock { $0 = true }
        for (sample, minutes) in samples {
            _ = try await hub.addRequest(sample.request(now: UnixMs(.now), expiresIn: .seconds(minutes * 60 + 20)))
        }
        session.setForeground(true)
        while session.pending.state.asOf == nil || session.pending.earlier.isEmpty {
            try await Task.sleep(for: .milliseconds(20))
        }
        if let index, session.pending.requests.indices.contains(index) {
            requestID = session.pending.requests[index].id
        }
    }

    /// `-screen <name>`, or `-scene <scene of the fake hub> [-index <n>]`.
    static func fromArguments() async -> Shot? {
        let options = UserDefaults.standard
        if let scene = options.string(forKey: "scene").flatMap(FakeScene.init(rawValue:)) {
            let index = options.object(forKey: "index") == nil ? nil : options.integer(forKey: "index")
            let samples = (options.string(forKey: "samples") ?? "").split(separator: ",").compactMap { text in
                let parts = text.split(separator: ":")
                return SampleRequest(rawValue: String(parts[0])).map { ($0, parts.count > 1 ? Double(parts[1]) ?? 40 : 40) }
            }
            return try? await Shot(scene: scene, index: index, samples: samples, isAsked: options.bool(forKey: "asked"))
        }
        return Shot(options.string(forKey: "screen") ?? "requests")
    }
}

/// `-box away`, `faster`, `refused` or `slow`: how the box of every request plays, see `FixtureBox`.
@MainActor func setBoxes(_ session: any SessionProviding) {
    guard let name = UserDefaults.standard.string(forKey: "box") else { return }
    for request in session.pending.requests {
        guard let decision = session.decision(for: request.id) as? FixtureDecision else { continue }
        switch name {
        case "away": decision.box = .isAway
        case "faster": decision.box = .isFaster
        case "refused": decision.box = .isRefused
        case "slow": decision.isSlow = true
        default: print("no such box: \(name)")
        }
    }
}

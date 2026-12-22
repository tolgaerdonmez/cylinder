import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct PushTests {
        private let push = PushConfiguration(topic: "dev.example.approver", environment: "production")
        private let token = Data([0xAB, 0x01])

        private func offers(_ rig: Rig, _ isOffered: Bool, targets: Targets) {
            rig.wire.handle { (call, hub) async throws(TransportError) in
                if call.path == "/v1/info", let info = try? (try await hub.send(call)).decoded(HubInfo.self) {
                    return .json(
                        HubInfo(
                            protocols: info.protocols, approval: info.approval, hubId: info.hubId,
                            ownerKeyFingerprint: info.ownerKeyFingerprint, timeMs: info.timeMs,
                            features: .init(events: true, push: isOffered), limits: info.limits))
                }
                guard call.path == "/v1/devices/self/push" else { return nil }
                targets.add(try? ContractJSON.decoder().decode(PushTarget.self, from: call.body))
                return TransportResponse(status: 204)
            }
        }

        private final class Targets: Sendable {
            private let list = Mutex<[PushTarget?]>([])
            var all: [PushTarget?] { list.withLock { $0 } }
            func add(_ target: PushTarget?) { list.withLock { $0.append(target) } }
        }

        @Test func hubWithoutPush() async throws {
            let rig = Rig(push: push)
            try await rig.pair()
            await rig.goLive()
            await until("it asked") { rig.wire.calls.contains("GET /v1/info") }
            await rig.session.push.setToken(token)
            #expect(!rig.session.push.isOffered && !rig.session.push.isRegistered)
            #expect(!rig.wire.calls.contains { $0.contains("push") })
        }

        @Test func buildWithoutTheEntitlement() async throws {
            let rig = Rig()
            let targets = Targets()
            offers(rig, true, targets: targets)
            try await rig.pair()
            await rig.goLive()
            await rig.session.push.setToken(token)
            #expect(!rig.session.push.isOffered && targets.all.isEmpty)
        }

        @Test func registersOnceForEachToken() async throws {
            let rig = Rig(push: push)
            let targets = Targets()
            offers(rig, true, targets: targets)
            try await rig.pair()
            await rig.goLive()
            await until("push is offered") { rig.session.push.isOffered }
            await rig.session.push.setToken(token)
            await rig.session.push.setToken(token)
            #expect(targets.all == [PushTarget(token: "ab01", topic: push.topic, environment: "production")])
            #expect(rig.session.push.isRegistered && !rig.session.notifications.canArriveLate)
            await rig.session.push.setToken(Data([1]))
            #expect(targets.all.count == 2)
        }

        @Test func messages() throws {
            func message(_ cy: [String: Any]) -> PushMessage? { PushMessage(["aps": [:], "cy": cy]) }
            #expect(message(["v": 1, "topic": "request", "id": "ar_1", "seq": 3])?.requestID == "ar_1")
            #expect(message(["v": 1, "topic": "request", "id": "ar_1", "state": "approved"])?.state == .approved)
            #expect(message(["v": 2, "topic": "request", "id": "ar_1"]) == nil)
            #expect(message(["v": 1, "topic": "request", "id": "../devices"]) == nil)
            #expect(PushMessage([:]) == nil)
        }

        private func message(_ id: String) throws -> PushMessage {
            try #require(PushMessage(["cy": ["v": 1, "topic": "request", "id": id]]))
        }

        @Test func textIsReplacedOnlyAfterTheChecks() async throws {
            let rig = try await Rig.live(.forgedRequest)
            for request in rig.session.pending.requests {
                #expect(await PushText.rewrite(try message(request.id), rig.configuration) == nil)
            }
            rig.session.setForeground(false)
            let good = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(good)
            let text = try #require(await PushText.rewrite(try message(good.id), rig.configuration))
            #expect(text.title == "A strong request is waiting" && text.body == "On devbox")
            // The app does not notify again about what the push has shown.
            let before = rig.notifier.posts.count
            _ = await rig.session.refreshInBackground()
            #expect(rig.notifier.posts.count == before)
            try await rig.hub.resolve(good.id, as: .approved)
            #expect(await PushText.rewrite(try message(good.id), rig.configuration) == nil)
        }

        @Test func extensionCannotReachTheHub() async throws {
            let rig = try await Rig.live(.twoPending)
            let id = try #require(rig.session.pending.requests.first?.id)
            rig.wire.cut(.timedOut)
            #expect(await PushText.rewrite(try message(id), rig.configuration) == nil)
            await rig.session.unpair()
            rig.wire.cut(nil)
            #expect(await PushText.rewrite(try message(id), rig.configuration) == nil)
        }
    }
}

extension CoreTests {
    @Suite struct AppIdentityTests {
        @Test func fromTheInfoPlist() throws {
            let info: [String: Any] = [
                "ApproverKeychainService": "dev.example.approver", "ApproverKeychainGroup": "dev.example.approver",
                "ApproverAppGroup": "group.dev.example.approver",
            ]
            let identity = try #require(AppIdentity(info: info))
            #expect(identity.keyStore.service == "dev.example.approver" && identity.appGroup != nil)
            #expect(identity.cacheDirectory().lastPathComponent == "dev.example.approver")
            // A debug build of the widget has no keys, so it reads the app's file.
            #expect(identity.readingConfiguration()?.keyStore.kind == .software)
            #expect(AppIdentity(info: nil) == nil)
            #expect(AppIdentity(info: ["ApproverKeychainService": "", "ApproverKeychainGroup": "x"]) == nil)
        }
    }
}

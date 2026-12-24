import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing
import UserNotifications

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct PushTests {
        private let push = PushConfiguration(topic: "dev.example.approver", environment: "production")
        private let token = Data([0xAB, 0x01])

        /// The hub's part of push, which the fake hub does not have.
        private final class PushHub: Sendable {
            private struct State {
                var isOffered = true
                var refusal: HubErrorCode?
                var targets: [PushTarget] = []
            }
            private let state = Mutex(State())
            var targets: [PushTarget] { state.withLock { $0.targets } }

            init(_ rig: Rig) {
                rig.wire.handle { [self] (call, hub) async throws(TransportError) in
                    if call.path == "/v1/info", let info = try? (try await hub.send(call)).decoded(HubInfo.self) {
                        return .json(
                            HubInfo(
                                protocols: info.protocols, approval: info.approval, hubId: info.hubId,
                                ownerKeyFingerprint: info.ownerKeyFingerprint, timeMs: info.timeMs,
                                features: .init(events: true, push: state.withLock { $0.isOffered }),
                                limits: info.limits))
                    }
                    guard call.path == "/v1/devices/self/push" else { return nil }
                    if let refusal = state.withLock({ $0.refusal }) { return .refusal(501, refusal) }
                    let target = try? ContractJSON.decoder().decode(PushTarget.self, from: call.body)
                    state.withLock { $0.targets += [target].compactMap(\.self) }
                    return TransportResponse(status: 204)
                }
            }

            func offers(_ isOffered: Bool) { state.withLock { $0.isOffered = isOffered } }
            func refuses(_ code: HubErrorCode?) { state.withLock { $0.refusal = code } }
        }

        /// As after a break of the connection.
        private func connectAgain(_ rig: Rig) async {
            rig.session.setForeground(false)
            rig.wire.forget()
            await rig.goLive()
            await until("the hub was asked again") { rig.wire.calls.contains("GET /v1/info") }
        }

        // MARK: Registration

        @Test func hubWithoutPush() async throws {
            let rig = Rig(push: push)
            try await rig.pair()
            #expect(rig.session.push.reach == .unknown)
            await rig.goLive()
            await until("the hub said no") { rig.session.push.reach == .off(.hub) }
            await rig.session.push.setToken(token)
            #expect(!rig.session.push.needsToken && rig.session.push.reach == .off(.hub))
            #expect(!rig.wire.calls.contains { $0.contains("push") })
        }

        @Test func buildWithoutTheEntitlement() async throws {
            let rig = Rig()
            let hub = PushHub(rig)
            try await rig.pair()
            await rig.goLive()
            await rig.session.push.setToken(token)
            #expect(!rig.session.push.needsToken && hub.targets.isEmpty && rig.session.push.reach == .off(.build))
            #expect(Rig(platform: .macos).session.push.reach == .notNeeded)
        }

        @Test func registersOnceForEachToken() async throws {
            let rig = Rig(push: push)
            let hub = PushHub(rig)
            try await rig.pair()
            await rig.goLive()
            await until("a token is wanted") { rig.session.push.needsToken }
            #expect(rig.session.push.reach == .unknown)
            await rig.session.push.setToken(token)
            await rig.session.push.setToken(token)
            #expect(hub.targets == [PushTarget(token: "ab01", topic: push.topic, environment: "production")])
            #expect(rig.session.push.reach == .on && !rig.session.push.needsToken)
            await rig.session.push.setToken(Data([1]))
            #expect(hub.targets.map(\.token) == ["ab01", "01"])
        }

        /// The hub's folder may have been deleted, or it may have a key only now.
        @Test func everyConnectionRegistersAgain() async throws {
            let rig = Rig(push: push)
            let hub = PushHub(rig)
            hub.offers(false)
            try await rig.pair()
            await rig.goLive()
            await until("the hub said no") { rig.session.push.reach == .off(.hub) }
            hub.offers(true)
            await connectAgain(rig)
            await until("a token is wanted") { rig.session.push.needsToken }
            await rig.session.push.setToken(token)
            #expect(rig.session.push.reach == .on)
            await connectAgain(rig)
            await until("it registers again") { hub.targets.count == 2 }
            #expect(!rig.session.push.needsToken)
            // Apple stopped taking the key.
            hub.offers(false)
            await connectAgain(rig)
            await until("the app says so") { rig.session.push.reach == .off(.hub) }
        }

        @Test func aRefusedRegistrationIsNotCalledPush() async throws {
            let rig = Rig(push: push)
            let hub = PushHub(rig)
            hub.refuses(.pushUnavailable)
            try await rig.pair()
            await rig.goLive()
            await until("a token is wanted") { rig.session.push.needsToken }
            await rig.session.push.setToken(token)
            #expect(rig.session.push.reach == .off(.hub))
            // Another failure says nothing about push.
            hub.refuses(HubErrorCode(rawValue: "internal"))
            await connectAgain(rig)
            #expect(rig.session.push.reach == .off(.hub))
            hub.refuses(nil)
            await connectAgain(rig)
            await until("it is taken now") { rig.session.push.reach == .on }
        }

        @Test func iOSGivesNoToken() async throws {
            let rig = Rig(push: push)
            let hub = PushHub(rig)
            try await rig.pair()
            await rig.goLive()
            await until("a token is wanted") { rig.session.push.needsToken }
            rig.session.push.tokenFailed()
            #expect(rig.session.push.reach == .off(.system) && !rig.session.push.needsToken)
            await connectAgain(rig)
            await until("it is asked for again") { rig.session.push.needsToken }
            await rig.session.push.setToken(token)
            #expect(rig.session.push.reach == .on)
            await rig.session.unpair()
            #expect(rig.session.push.reach == .unknown && !rig.session.push.needsToken && hub.targets.count == 1)
        }

        // MARK: What the build may register

        private func profile(_ environment: String?) -> Data {
            let entitlements = environment.map { "<key>aps-environment</key><string>\($0)</string>" } ?? ""
            let list = """
                <?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Entitlements</key>\
                <dict>\(entitlements)</dict></dict></plist>
                """
            return Data([0x30, 0x82, 0xFF]) + Data(list.utf8) + Data([0xA0, 0x00, 0xFE])
        }

        @Test func theProfileSaysWhichService() {
            let info = ["ApproverPush": "YES", "CFBundleIdentifier": "dev.example.approver"]
            func made(_ profile: Data?) -> PushConfiguration? { PushConfiguration(info: info, profile: profile) }
            #expect(made(profile("development"))?.environment == "sandbox")
            #expect(made(profile("production"))?.environment == "production")
            #expect(made(profile("development"))?.topic == "dev.example.approver")
            #expect(made(nil)?.environment == "production")
            #expect(made(profile(nil)) == nil && made(profile("other")) == nil && made(Data("junk".utf8)) == nil)
            for push in ["NO", "", nil] {
                var other = info
                other["ApproverPush"] = push
                #expect(PushConfiguration(info: other, profile: profile("development")) == nil)
            }
        }

        // MARK: What a push shows

        @Test func messages() throws {
            func message(_ cy: [String: Any]) -> PushMessage? { PushMessage(["aps": [:], "cy": cy]) }
            #expect(message(["v": 1, "topic": "request", "id": "ar_1", "seq": 3])?.requestID == "ar_1")
            #expect(message(["v": 1, "topic": "request", "id": "ar_1", "state": "approved"])?.state == .approved)
            #expect(message(["v": 2, "topic": "request", "id": "ar_1"]) == nil)
            #expect(message(["v": 1, "topic": "request", "id": "../devices"]) == nil)
            #expect(PushMessage([:]) == nil)
        }

        @Test func aTapOpensItsRequest() async throws {
            let rig = try await Rig.live(.twoPending)
            let id = try #require(rig.session.pending.requests.first?.id)
            let link = try #require(try message(id).link)
            #expect(await rig.session.open(link) == .request(id: id))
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
            #expect(text.title == "A strong request is waiting" && text.body == "On devbox" && !text.isQuiet)
            // The app does not notify again about what the push has shown.
            let before = rig.notifier.posts.count
            _ = await rig.session.refreshInBackground()
            #expect(rig.notifier.posts.count == before && rig.notifier.badge == text.badge)
        }

        /// Apple kept the push while the phone was away.
        @Test func aRequestThatIsOverMakesNoSound() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.setForeground(false)
            let request = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(request)
            try await rig.hub.resolve(request.id, as: .approved)
            let text = try #require(await PushText.rewrite(try message(request.id), rig.configuration))
            #expect(text == PushArrival(
                title: "A request is over", body: "On devbox", badge: 0, isQuiet: true, isTimeSensitive: false))
            // The next look takes it away.
            _ = await rig.session.refreshInBackground()
            #expect(rig.notifier.removed.contains(request.id))
        }

        @Test func detailsOnlyWhenTheOwnerWantsThem() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.setForeground(false)
            let request = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(request)
            let plain = try #require(await PushText.rewrite(try message(request.id), rig.configuration))
            #expect(!"\(plain)".contains("acme"))
            rig.session.notifications.showsDetails = true
            let told = try #require(await PushText.rewrite(try message(request.id), rig.configuration))
            #expect(told.body.hasPrefix("devbox: ") && told.body.contains(request.title))
            #expect(!told.body.contains(request.prompt.explanation.what.description))
            #expect(told.isQuiet, "he was told already")
        }

        // MARK: The extension

        /// What the hub sends.
        private func content(_ id: String) -> UNMutableNotificationContent {
            let content = UNMutableNotificationContent()
            content.title = "cylinder"
            content.body = "A request is waiting"
            content.sound = .default
            content.userInfo = ["cy": ["v": 1, "topic": "request", "id": id, "seq": 3]]
            return content
        }

        private final class Shown: @unchecked Sendable {
            var all: [UNNotificationContent] = []
        }

        private func answer(_ id: String) -> (PushAnswer, Shown) {
            let shown = Shown()
            return (PushAnswer(content(id)) { shown.all.append($0) }, shown)
        }

        @Test func theExtensionChangesThePush() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.setForeground(false)
            let request = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(request)
            let (answer, shown) = answer(request.id)
            await answer.work(rig.configuration)
            // Too late: it was given already.
            answer.timeIsUp()
            try #require(shown.all.count == 1)
            let content = shown.all[0]
            #expect(content.title == "A strong request is waiting" && content.body == "On devbox")
            #expect(content.sound != nil && content.badge == 1)
            #expect(content.interruptionLevel == .timeSensitive)
            #expect(PushMessage(content.userInfo)?.requestID == request.id)
            // The hub tried again, because Apple's first answer got lost.
            let (second, again) = self.answer(request.id)
            await second.work(rig.configuration)
            #expect(again.all.first?.sound == nil && again.all.first?.interruptionLevel == .passive)
        }

        @Test func aWordPushDoesNotBreakThroughFocus() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.setForeground(false)
            let request = rig.request(.docsTypo)
            _ = try await rig.hub.addRequest(request)
            let (answer, shown) = answer(request.id)
            await answer.work(rig.configuration)
            let notification = try #require(shown.all.first)
            #expect(notification.title == "A request is waiting" && notification.body == "On mac")
            #expect(notification.interruptionLevel == .active)
        }

        @Test func theGenericTextStays() async throws {
            let rig = try await Rig.live(.twoPending)
            let id = try #require(rig.session.pending.requests.first?.id)
            func expectGeneric(_ configuration: SessionConfiguration?, _ why: Comment) async {
                let (answer, shown) = answer(id)
                await answer.work(configuration)
                #expect(shown.all.map(\.title) == ["cylinder"], why)
                #expect(shown.all.map(\.body) == ["A request is waiting"] && shown.all[0].sound != nil, why)
                #expect(shown.all.first?.interruptionLevel == .active, why)
            }
            await expectGeneric(nil, "a build without its settings")
            rig.wire.cut(.timedOut)
            await expectGeneric(rig.configuration, "the hub cannot be reached")
            await rig.session.unpair()
            rig.wire.cut(nil)
            await expectGeneric(rig.configuration, "not paired any more")
        }

        @Test func theTimeIsUp() async throws {
            let rig = try await Rig.live(.twoPending)
            let id = try #require(rig.session.pending.requests.first?.id)
            rig.wire.handle { (_, _) async throws(TransportError) in
                try? await Task.sleep(for: .seconds(60))
                return nil
            }
            let (answer, shown) = answer(id)
            let work = Task { await answer.work(rig.configuration) }
            try await Task.sleep(for: .milliseconds(50))
            #expect(shown.all.isEmpty)
            answer.timeIsUp()
            #expect(shown.all.map(\.body) == ["A request is waiting"])
            work.cancel()
            await work.value
            #expect(shown.all.count == 1)
        }

        @Test func whetherNotificationsAreAllowed() async throws {
            let rig = Rig()
            #expect(rig.session.notifications.isAllowed == nil)
            rig.notifier.allows(false)
            await rig.session.notifications.refreshPermission()
            #expect(rig.session.notifications.isAllowed == false)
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

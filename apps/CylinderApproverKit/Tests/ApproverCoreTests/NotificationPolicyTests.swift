import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct NotificationPolicyTests {
        private let fixtures = Fixtures.fixed

        private func changes(
            _ requests: [RequestModel], _ memory: inout NotificationMemory, notices: [DeviceNotice] = []
        ) -> NotificationChanges {
            NotificationPolicy.changes(requests: requests, notices: notices, badge: requests.count, memory: &memory)
        }

        @Test func detailsOff() throws {
            var memory = NotificationMemory()
            let post = try #require(changes([fixtures.strongRequest], &memory).post.first)
            #expect(post.title == "A strong request is waiting" && post.body == "On devbox")
            #expect(post.id == fixtures.strongRequest.id)
            #expect(post.link?.absoluteString == "cylinder-approver://request/\(post.id)")
        }

        @Test func detailsOnNeverShowTheAgentsWords() throws {
            var memory = NotificationMemory(showsDetails: true)
            let post = try #require(changes([fixtures.hostileTextRequest], &memory).post.first)
            #expect(post.title == "A request is waiting" && post.body == "devbox: github-worker on acme/app")
        }

        @Test func eachOnceAndGoneWhenDecided() {
            var memory = NotificationMemory()
            #expect(changes([fixtures.strongRequest, fixtures.wordRequest], &memory).post.count == 2)
            let again = changes([fixtures.strongRequest, fixtures.wordRequest], &memory)
            #expect(again.post.isEmpty && again.remove.isEmpty)
            let decided = changes([fixtures.wordRequest], &memory)
            #expect(decided.remove == [fixtures.strongRequest.id] && decided.badge == 1)
        }

        @Test func onlyWhatThisDeviceMayDecide() {
            var memory = NotificationMemory()
            #expect(changes([fixtures.notDecidableRequest], &memory).post.isEmpty)
        }

        @Test func knownRequestIsNoNewsAndStaysRemembered() {
            var memory = NotificationMemory()
            let first = NotificationPolicy.changes(
                requests: [fixtures.strongRequest, fixtures.wordRequest], notices: [], badge: 2,
                known: [fixtures.strongRequest.id], memory: &memory)
            #expect(first.post.map(\.id) == [fixtures.wordRequest.id])
            #expect(first.remove.isEmpty && first.badge == 2)
            #expect(memory.posted == [fixtures.strongRequest.id, fixtures.wordRequest.id])
            // Once the short suppression window is over, it is still remembered as already seen.
            let later = NotificationPolicy.changes(
                requests: [fixtures.strongRequest, fixtures.wordRequest], notices: [], badge: 2,
                known: [], memory: &memory)
            #expect(later.post.isEmpty && later.remove.isEmpty)
        }

        /// Whoever imitates the hub can invent requests without end. They make one notification.
        @Test func forgeriesShareOneNotification() {
            var memory = NotificationMemory(showsDetails: true)
            let forged = (0..<50).map { fixtures.unverifiedRequest.with(id: "ar_\($0)") }
            let first = changes(forged + [fixtures.unreadableRequest], &memory)
            #expect(first.post.count == 1 && !first.post[0].body.contains("acme"))
            #expect(
                changes([fixtures.unreadableRequest], &memory) == NotificationChanges(post: [], remove: [], badge: 1))
            #expect(changes([], &memory).remove == [NotificationPolicy.unverifiedID])
        }

        @Test func newRequestAndDecidedElsewhere() async throws {
            let rig = try await Rig.live(.quiet)
            #expect(rig.notifier.posts.isEmpty)
            let request = rig.request(.parserFix)
            _ = try await rig.hub.addRequest(request)
            await until("it is posted") { rig.notifier.shown[request.id] != nil && rig.notifier.badge == 1 }
            try await rig.hub.resolve(request.id, as: .denied)
            await until("it is gone") { rig.notifier.shown.isEmpty && rig.notifier.badge == 0 }
            #expect(rig.notifier.posts.count == 1)
        }

        // MARK: In the background

        @Test func refreshFindsANewRequestAndTellsOnce() async throws {
            let rig = Rig()
            try await rig.pair()
            // The app was started by the system for this: never in front.
            rig.session = rig.newSession()
            _ = try await rig.hub.addRequest(rig.request(.parserFix))
            #expect(await rig.session.refreshInBackground())
            #expect(rig.notifier.posts.count == 1 && rig.notifier.badge == 1)
            #expect(await rig.session.refreshInBackground())
            rig.session = rig.newSession()
            #expect(await rig.session.refreshInBackground())
            #expect(rig.notifier.posts.count == 1)
            #expect(!rig.wire.calls.contains("GET /v1/events"))
            #expect(rig.prompts.reasons.isEmpty && WidgetSnapshot.load(from: rig.folder)?.pending == 1)
            rig.wire.cut(.timedOut)
            #expect(await !rig.session.refreshInBackground())
            // Not reachable is not "nothing waits".
            #expect(rig.notifier.shown.count == 1)
        }

        @Test func waitingInTheBackground() async throws {
            let rig = Rig()
            #expect(await rig.session.backgroundWait() == nil)
            try await rig.pair()
            _ = await rig.session.refreshInBackground()
            let call = try #require(await rig.session.backgroundWait())
            #expect(call.url?.path() == "/v1/summary" && call.url?.query()?.contains("wait=300") == true)
            #expect(call.value(forHTTPHeaderField: "Cy-Valid-Until") != nil)
        }

        @Test func detailsAreRemembered() async throws {
            let rig = try await Rig.live(.quiet)
            #expect(!rig.session.notifications.showsDetails)
            rig.session.notifications.showsDetails = true
            rig.session = rig.newSession()
            #expect(rig.session.notifications.showsDetails)
        }
    }
}

extension CoreTests {
    @MainActor
    @Suite struct MenuBarStateTests {
        @Test func automaticGrantsChangeNothing() async throws {
            // 31 automatic grants and hundreds of events, and then a request.
            let rig = try await Rig.live(.quiet)
            #expect(rig.session.menuBar == MenuBarState(pending: 0, hasDangerous: false))
            #expect(rig.session.grants.counts.auto > 0)
            _ = try await rig.hub.addRequest(rig.request(.readPulls))
            await until("one waits") { rig.session.menuBar == MenuBarState(pending: 1, hasDangerous: false) }
            _ = try await rig.hub.addRequest(rig.request(.friendlyAdmin))
            await until("a dangerous one waits") { rig.session.menuBar == MenuBarState(pending: 2, hasDangerous: true) }
        }

        /// `submitted` rows are in the hub's list, and not in its count.
        @Test func whatWasDecidedDoesNotCount() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.clusterAdmin))
            await until("one waits") { rig.session.menuBar.pending == 1 }
            try await flow.tickAndApprove()
            await until("nothing waits") { rig.session.menuBar == MenuBarState(pending: 0, hasDangerous: false) }
            #expect(rig.session.pending.requests.isEmpty)
        }
    }
}

extension CoreTests {
    @MainActor
    @Suite struct WidgetEntryTests {
        @Test func staleWidget() throws {
            let now = Fixtures.fixed.now
            let old = WidgetSnapshot(
                pending: 2, nextExpiryAt: now.addingTimeInterval(600), asOf: now.addingTimeInterval(-2400))
            let entries = WidgetEntryModel.timeline(for: old, from: now)
            #expect(entries.count == 2 && entries.allSatisfy { $0.pending == 2 && $0.asOf == old.asOf })
            #expect(entries[0].nextExpiryAt == old.nextExpiryAt)
            #expect(entries[1].date == old.nextExpiryAt && entries[1].nextExpiryAt == nil)
            let past = WidgetSnapshot(pending: 1, nextExpiryAt: now.addingTimeInterval(-1), asOf: now)
            #expect(WidgetEntryModel.timeline(for: past, from: now).map(\.nextExpiryAt) == [nil])
            #expect(WidgetEntryModel.timeline(for: nil, from: now).map(\.pending) == [nil])
        }

        @Test func onlyCountsAndTimes() async throws {
            let rig = try await Rig.live(.twoPending)
            let text = try String(contentsOf: rig.folder.appending(path: "widget-v1.json"), encoding: .utf8)
            #expect(!text.contains("acme") && !text.contains("devbox") && !text.contains("ar_"))
            _ = try await rig.hub.addRequest(rig.request(.issueTriage))
            // The widget asks by itself, and falls back to the file.
            #expect(await WidgetSnapshot.fetch(rig.configuration)?.pending == 3)
            rig.wire.cut(.timedOut)
            #expect(await WidgetSnapshot.fetch(rig.configuration)?.pending == 3)
            await rig.session.unpair()
            #expect(WidgetSnapshot.load(from: rig.folder) == nil)
            #expect(await WidgetSnapshot.fetch(rig.configuration) == nil)
        }
    }
}

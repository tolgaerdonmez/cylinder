import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct ActivityTests {
        private func seqs(_ store: any ActivityProviding) -> [Int64] { store.entries.map(\.id) }
        private func rollups(_ store: any ActivityProviding) -> [ActivityRollupModel] {
            store.entries.compactMap { if case .rollup(let rollup) = $0 { rollup } else { nil } }
        }

        @Test func routineEventsAreFolded() async throws {
            let rig = try await Rig.live(.busyDay)
            let activity = rig.session.activity
            #expect(activity.filter == .notable && activity.hasMore)
            #expect(activity.entries.count == 50)
            for case .event(let event) in activity.entries { #expect(event.level != .routine) }
            #expect(rollups(activity).map(\.count).max() ?? 0 > 200)
        }

        @Test func openARollup() async throws {
            let rig = try await Rig.live(.busyDay)
            let rollup = try #require(rollups(rig.session.activity).first { $0.count > 200 })
            let events = try await rig.session.activity.events(in: rollup)
            #expect(events.count == rollup.count)
            #expect(
                events.allSatisfy {
                    $0.box == rollup.box && $0.level == .routine && $0.at >= rollup.from && $0.at < rollup.to
                })
        }

        @Test func filters() async throws {
            let rig = try await Rig.live(.quiet)
            let activity = rig.session.activity
            await activity.show(.attention, box: nil)
            #expect(!activity.entries.isEmpty && rollups(activity).isEmpty)
            await activity.show(.everything, box: "mac")
            #expect(activity.box == "mac" && !activity.entries.isEmpty)
            for case .event(let event) in activity.entries { #expect(event.box == "mac") }
            #expect(activity.days.allSatisfy { $0.box == "mac" })
        }

        @Test func moreAndRefreshKeepOneList() async throws {
            let rig = try await Rig.live(.busyDay)
            let activity = rig.session.activity
            await activity.loadMore()
            await activity.loadMore()
            let before = seqs(activity)
            #expect(before.count > 100 && before == before.sorted(by: >) && Set(before).count == before.count)
            _ = try await rig.hub.addRequest(rig.request(.issueTriage))
            await until("the new event is there") { (seqs(activity).first ?? 0) > before[0] }
            let after = seqs(activity)
            #expect(after == after.sorted(by: >) && Set(after).count == after.count)
            #expect(after.count > before.count - 5 && after.last == before.last)
            // No hour of a box twice.
            let hours = rollups(activity).map { "\($0.box) \($0.from)" }
            #expect(Set(hours).count == hours.count)
        }

        @Test func theEndIsTheEnd() async throws {
            let rig = try await Rig.live(.quiet)
            let activity = rig.session.activity
            await activity.show(.attention, box: nil)
            for _ in 0..<20 where activity.hasMore { await activity.loadMore() }
            #expect(!activity.hasMore)
        }

        @Test func todayIsThereWithoutAnEvent() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.handle { (call, _) async throws(TransportError) in
                call.path.hasPrefix("/v1/activity/stats") ? .json(ActivityStats(days: [])) : nil
            }
            await rig.session.activity.refresh()
            #expect(rig.session.activity.days.map(\.box) == ["devbox", "harbor", "mac"])
            #expect(rig.session.activity.days.allSatisfy { $0.auto == 0 && $0.day.count == 10 })
        }

        @Test func reportsCannotReorderALine() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.handle { (call, _) async throws(TransportError) in
                guard call.path.hasPrefix("/v1/activity?") else { return nil }
                return .json(
                    ActivityPage(
                        items: [
                            .event(
                                ActivityEvent(
                                    seq: 1, level: .notable, at: Clock.start, box: "devbox", action: "grant.denied",
                                    request: "ar_1/../x", title: "a\u{202E}b\nc")),
                            .unknown(type: "later", seq: 0),
                        ], nextBefore: nil))
            }
            await rig.session.activity.refresh()
            guard case .event(let event)? = rig.session.activity.entries.first else { return #expect(Bool(false)) }
            #expect(event.title == "a b c" && event.requestID == nil && rig.session.activity.entries.count == 1)
        }
    }
}

import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct ConnectionTests {
        private let local = "http://127.0.0.1:7717"

        private func problem(_ session: Session) -> HubProblem? {
            if case .unavailable(let problem, _) = session.connection { problem } else { nil }
        }

        @Test func aShortBreakIsNotShown() async throws {
            let rig = try await Rig.live(.quiet)
            rig.session.setForeground(false)
            let session = Session(
                rig.configuration,
                pace: {
                    var pace = Pace.fast
                    pace.grace = .seconds(60)
                    return pace
                }())
            rig.session = session
            await session.start()
            await rig.goLive()
            rig.wire.forget()
            rig.wire.cut(.connectionLost)
            try await Task.sleep(for: .milliseconds(100))
            #expect(session.connection == .live)
            rig.wire.cut(nil)
            await until("it follows again", within: .seconds(10)) { rig.wire.calls.contains("GET /v1/events") }
            _ = try await rig.hub.addRequest(rig.request(.readPulls))
            await until("nothing was missed", within: .seconds(10)) { session.pending.requests.count == 1 }
        }

        @Test func aLongBreakIsShownWithItsBeginning() async throws {
            let rig = try await Rig.live(.quiet)
            let before = rig.clock.now
            rig.wire.cut(.timedOut)
            await until("it is shown") { problem(rig.session) != nil }
            guard case .unavailable(_, let since?) = rig.session.connection else { return #expect(Bool(false)) }
            #expect(since >= before && since <= rig.clock.now)
            // What happened meanwhile is there afterwards.
            _ = try await rig.hub.addRequest(rig.request(.readPulls))
            rig.wire.cut(nil)
            await rig.session.reconnect()
            await until("it caught up") { rig.session.connection == .live && rig.session.pending.requests.count == 1 }
        }

        @Test func clockWrong() async throws {
            let rig = Rig()
            try await rig.pair()
            await rig.hub.enter(.clockSkew)
            rig.session.setForeground(true)
            await until("it is shown") { problem(rig.session) != nil }
            guard case .clockWrong(let device, let hub?) = problem(rig.session) else {
                return #expect(Bool(false), "\(rig.session.connection)")
            }
            #expect(hub.rawValue - device.rawValue > 46 * 60_000)
            // Asking again would not help, so nobody does.
            rig.wire.forget()
            try await Task.sleep(for: .milliseconds(150))
            #expect(rig.wire.calls.isEmpty)
        }

        @Test func appTooOld() async throws {
            let rig = Rig()
            try await rig.pair()
            await rig.hub.enter(.tooOld)
            rig.session.setForeground(true)
            await until("it is shown") { problem(rig.session) == .appTooOld }
            #expect(!rig.session.connection.allowsActions)
        }

        @Test func backgroundStopsTheStream() async throws {
            let rig = try await Rig.live(.quiet)
            await until("the earlier requests are there") { !rig.session.pending.earlier.isEmpty }
            rig.session.setForeground(false)
            #expect(!rig.session.connection.allowsActions)
            rig.wire.forget()
            _ = try await rig.hub.addRequest(rig.request(.readPulls))
            try await Task.sleep(for: .milliseconds(100))
            #expect(rig.wire.calls.isEmpty)
            await rig.goLive()
            await until("it caught up") { rig.session.pending.requests.count == 1 }
        }

        /// The hub on this Mac is down at its local address and answers at the tailnet one.
        @Test func theMacTriesTheRostersAddressesAfterItsOwn() async throws {
            let rig = Rig(.quiet, platform: .macos)
            try await rig.pair(hub: local)
            // The fake names the address of the newest device, so a phone joins.
            let phone = Wire(rig.hub.transport)
            rig.others[Rig.tailnet] = phone
            _ = try await Rig.helper(on: rig.hub)
            await rig.goLive()
            await until("the roster is newer") { rig.session.link.pairing?.trust.hubURLs == [local, Rig.tailnet] }
            rig.wire.cut(.connectionRefused)
            await until("it found the other way") {
                rig.session.connection == .live && rig.session.link.endpoint?.description == Rig.tailnet
            }
            guard case .paired(let me) = rig.session.phase else { return #expect(Bool(false)) }
            #expect(me.hubAddress == Rig.tailnet)
            rig.wire.cut(nil)
            await rig.session.reconnect()
            #expect(rig.session.link.endpoint?.description == local)
        }

        @Test func theMacNoticesThatPhonesCannotReachIt() async throws {
            let rig = Rig(.quiet, platform: .macos)
            try await rig.pair(hub: local)
            let tailnet = Wire(rig.hub.transport)
            rig.others[Rig.tailnet] = tailnet
            _ = try await Rig.helper(on: rig.hub)
            await rig.goLive()
            await until("it looked") { rig.session.phoneAccess == .reachable }
            tailnet.cut(.timedOut)
            await until("it noticed") { if case .unreachable = rig.session.phoneAccess { true } else { false } }
            #expect(rig.session.connection == .live)
            tailnet.cut(nil)
            await until("it is over") { rig.session.phoneAccess == .reachable }
            // Another machine that answers there is not this hub.
            rig.others[Rig.tailnet] = FakeHubs.make(scene: .quiet, now: Clock.start).transport
            await until("it noticed") { if case .unreachable = rig.session.phoneAccess { true } else { false } }
            #expect(!tailnet.calls.contains { $0 != "GET /v1/info" })
        }

        @Test func aPhoneDoesNotLook() async throws {
            let rig = try await Rig.live(.quiet)
            try await Task.sleep(for: .milliseconds(100))
            #expect(rig.session.phoneAccess == .unknown && !rig.wire.calls.contains("GET /v1/info"))
        }
    }
}

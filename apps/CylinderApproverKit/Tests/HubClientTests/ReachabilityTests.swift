import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

@Suite struct ReachabilityTests {
    private static let phone = HubEndpoint.https(URL(string: "https://mac.example-tailnet.ts.net:8443")!)
    private static let other = HubEndpoint.https(URL(string: "https://hub.example.com")!)
    private static let locals = [
        HubEndpoint.loopback(URL(string: "http://127.0.0.1:7717")!), .unixSocket(path: "/tmp/hub.sock"),
    ]

    private func problem(_ error: HubError, _ endpoint: HubEndpoint = phone, tailnet: Bool = true) -> HubProblem? {
        Reachability.problem(for: error, endpoint: endpoint, hasTailnetAddress: tailnet, deviceTime: 5)
    }

    private func refused(_ status: Int, _ code: HubErrorCode, hubTime: UnixMs? = nil) -> HubError {
        .refused(HubRefusal(status: status, code: code, message: "", hubTime: hubTime))
    }

    private func isOther(_ problem: HubProblem?) -> Bool { if case .other = problem { true } else { false } }

    @Test func tailscaleOffOnThePhone() {
        #expect(problem(.transport(.nameNotResolved), tailnet: false) == .tailnetOff)
        // The name still resolves from a cache, or a public network answers for every name.
        for error in [TransportError.timedOut, .connectionRefused, .connectionLost, .tls("")] {
            #expect(problem(.transport(error), tailnet: false) == .tailnetOff)
        }
    }

    /// Asleep, offline, or awake with another VPN in place of Tailscale: only silence.
    @Test func macSilent() {
        #expect(problem(.transport(.timedOut)) == .hubMachineSilent)
        #expect(problem(.transport(.connectionLost)) == .hubMachineSilent)
        #expect(problem(.transport(.timedOut), Self.other, tailnet: false) == .hubMachineSilent)
    }

    @Test func hubNotRunning() {
        #expect(problem(.hubNotRunning) == .hubNotRunning)
        #expect(problem(.transport(.connectionRefused)) == .hubNotRunning)
        for endpoint in Self.locals {
            for error in [TransportError.connectionRefused, .timedOut, .connectionLost] {
                #expect(problem(.transport(error), endpoint, tailnet: false) == .hubNotRunning)
            }
        }
    }

    @Test func answersOfTheHub() {
        #expect(problem(refused(401, .clockSkew, hubTime: 9)) == .clockWrong(device: 5, hub: 9))
        #expect(problem(refused(401, .clockSkew)) == .clockWrong(device: 5, hub: nil))
        #expect(problem(refused(400, .unsupportedVersion)) == .appTooOld)
        #expect(problem(refused(403, .deviceRevoked)) == .deviceRevoked)
        #expect(isOther(problem(refused(401, .unauthenticated))))
        #expect(isOther(problem(refused(500, HubErrorCode(rawValue: "internal")))))
        #expect(isOther(problem(.unreadable("HTTP 404"))))
    }

    @Test func errorsAboutOneRequestAreNoProblem() {
        let special: Set<HubErrorCode> = [.clockSkew, .unsupportedVersion, .deviceRevoked, .unauthenticated]
        for code in HubErrorCode.all where !special.contains(code) {
            #expect(problem(refused(code == .pushUnavailable ? 501 : 409, code)) == nil)
        }
        #expect(problem(.transport(.cancelled)) == nil)
        #expect(problem(.transport(.cancelled), Self.locals[0]) == nil)
    }

    @Test func theRestSaysWhatHappened() {
        #expect(isOther(problem(.transport(.nameNotResolved))))
        #expect(isOther(problem(.transport(.offline), tailnet: false)))
        #expect(isOther(problem(.transport(.tls("expired")))))
        #expect(problem(.transport(.other("x"))) == .other("x"))
    }

    @Test func tailnetAddresses() {
        let check = ReachabilityImplementation.isTailnetAddress
        #expect(check([100, 64, 0, 1], "utun4"))
        #expect(check([100, 127, 255, 254], "utun4"))
        #expect(!check([100, 63, 0, 1], "utun4"))
        #expect(!check([100, 128, 0, 1], "utun4"))
        #expect(!check([10, 2, 0, 2], "utun5"))
        // A mobile carrier hands out the same range.
        #expect(!check([100, 64, 0, 1], "pdp_ip0"))
        let prefix: [UInt8] = [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE0]
        #expect(check(prefix + Array(repeating: 1, count: 10), "utun4"))
        #expect(!check([0xFE, 0x80] + Array(repeating: 0, count: 14), "utun4"))
        #expect(!check([], "lo0"))
        // Ends, whatever this machine has.
        _ = Reachability.hasTailnetAddress()
    }
}

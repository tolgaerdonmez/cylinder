import ApprovalProtocol
import Foundation

enum ReachabilityImplementation {
    static func problem(
        for error: HubError, endpoint: HubEndpoint, hasTailnetAddress: Bool, deviceTime: UnixMs
    ) -> HubProblem? {
        switch error {
        case .hubNotRunning:
            return .hubNotRunning
        case .unreadable(let what):
            return .other("The answer is not from a hub this app knows (\(what)).")
        case .refused(let refusal):
            return problem(for: refusal, deviceTime: deviceTime)
        case .transport(let error):
            if case .https(let url) = endpoint {
                return remoteProblem(for: error, url: url, hasTailnetAddress: hasTailnetAddress)
            }
            return localProblem(for: error)
        }
    }

    private static func problem(for refusal: HubRefusal, deviceTime: UnixMs) -> HubProblem? {
        switch refusal.code {
        case .clockSkew: .clockWrong(device: deviceTime, hub: refusal.hubTime)
        case .unsupportedVersion: .appTooOld
        case .deviceRevoked: .deviceRevoked
        // Every call of this device gets it, so it is about the hub and not about one request.
        case .unauthenticated: .other("The hub does not know this device.")
        case .pushUnavailable: nil
        default: refusal.status >= 500 ? .other("The hub failed. Its log says why.") : nil
        }
    }

    /// The hub on this Mac. The machine is there, so whatever fails is the hub.
    private static func localProblem(for error: TransportError) -> HubProblem? {
        switch error {
        case .cancelled: nil
        case .connectionRefused, .connectionLost, .timedOut, .offline, .nameNotResolved: .hubNotRunning
        case .tls(let what), .other(let what): .other(what)
        }
    }

    /// The hub behind its tailnet name. A Mac that sleeps, is offline, or left the tailnet because
    /// another VPN is on looks the same from here: the name resolves and nothing answers.
    private static func remoteProblem(
        for error: TransportError, url: URL, hasTailnetAddress: Bool
    ) -> HubProblem? {
        // Without a tailnet nothing that answers, or stays silent, under a tailnet name is the hub's
        // machine. The name can still resolve: from a cache, or from a network that answers for all.
        let isCutOff = !hasTailnetAddress && isTailnetName(url)
        return switch error {
        case .cancelled: nil
        case .offline: .other("This device is offline.")
        case .nameNotResolved:
            hasTailnetAddress
                ? .other("Tailscale is on, but does not know the name \(url.host() ?? "of the hub").") : .tailnetOff
        case .timedOut, .connectionLost: isCutOff ? .tailnetOff : .hubMachineSilent
        case .connectionRefused: isCutOff ? .tailnetOff : .hubNotRunning
        case .tls(let what): isCutOff ? .tailnetOff : .other("No secure connection to the hub: \(what)")
        case .other(let what): .other(what)
        }
    }

    private static func isTailnetName(_ url: URL) -> Bool { url.host()?.lowercased().hasSuffix(".ts.net") ?? false }

    static func hasTailnetAddress() -> Bool {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0 else { return false }
        defer { freeifaddrs(first) }
        var next = first
        while let entry = next?.pointee {
            next = entry.ifa_next
            guard let address = entry.ifa_addr, entry.ifa_flags & UInt32(IFF_UP) != 0 else { continue }
            if isTailnetAddress(bytes(of: address), interface: String(cString: entry.ifa_name)) { return true }
        }
        return false
    }

    /// The raw address, empty for other families.
    private static func bytes(of address: UnsafeMutablePointer<sockaddr>) -> [UInt8] {
        switch Int32(address.pointee.sa_family) {
        case AF_INET:
            address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                withUnsafeBytes(of: $0.pointee.sin_addr) { Array($0) }
            }
        case AF_INET6:
            address.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) {
                withUnsafeBytes(of: $0.pointee.sin6_addr) { Array($0) }
            }
        default: []
        }
    }

    /// `100.64.0.0/10` counts only on a tunnel: mobile carriers give the same range to the phone's
    /// own interface. `fd7a:115c:a1e0::/48` belongs to Tailscale alone.
    static func isTailnetAddress(_ address: [UInt8], interface: String) -> Bool {
        switch address.count {
        case 4: interface.hasPrefix("utun") && address[0] == 100 && address[1] & 0xC0 == 64
        case 16: address.starts(with: [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE0])
        default: false
        }
    }
}

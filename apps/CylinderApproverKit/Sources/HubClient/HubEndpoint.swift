import ApprovalProtocol
import Foundation

/// Reads a hub base address. Everything that is not exactly one of the three forms is refused:
/// what follows is only ever appended to a clean `scheme://host[:port]`.
enum HubEndpointImplementation {
    static func parse(_ address: String, platform: DevicePlatform) throws(HubEndpointError) -> HubEndpoint {
        guard !address.isEmpty, address.unicodeScalars.allSatisfy({ $0.value > 0x20 || $0 == " " }) else {
            throw .malformed
        }
        // An unknown platform gets the strict rules of iOS.
        let isMac = platform == .macos
        if address.hasPrefix("unix:") {
            let path = String(address.dropFirst("unix:".count))
            guard path.hasPrefix("/"), path.count > 1 else { throw .malformed }
            guard isMac else { throw .notAllowedOnThisPlatform }
            return .unixSocket(path: path)
        }
        guard address.unicodeScalars.allSatisfy({ $0.isASCII && $0 != " " }),
            let parts = URLComponents(string: address), let scheme = parts.scheme?.lowercased(),
            let host = parts.host, !host.isEmpty, !host.contains("%"),
            parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
            parts.path.isEmpty || parts.path == "/",
            parts.port.map({ (1...65535).contains($0) }) ?? true
        else { throw .malformed }

        // Rebuilt from the parts, so a trailing slash or an empty port cannot end up in a call.
        var clean = URLComponents()
        clean.scheme = scheme
        clean.host = host
        clean.port = parts.port
        guard let url = clean.url else { throw .malformed }
        switch scheme {
        case "https":
            return .https(url)
        case "http":
            // Only the literal addresses: a name can be pointed elsewhere.
            guard isMac, ["127.0.0.1", "[::1]", "::1"].contains(host) else { throw .notAllowedOnThisPlatform }
            return .loopback(url)
        default:
            throw .malformed
        }
    }
}

enum HubTransportsImplementation {
    static func transport(for endpoint: HubEndpoint) -> any HubTransport {
        switch endpoint {
        case .https(let url): URLSessionTransport(base: url)
        case .loopback, .unixSocket: LocalTransport(endpoint: endpoint)
        }
    }
}

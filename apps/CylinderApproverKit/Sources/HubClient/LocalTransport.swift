import Foundation
import Network

/// The hub on this Mac, over its Unix socket or its loopback port, with a small HTTP/1.1 client.
/// URLSession cannot open a Unix socket. Loopback goes the same way, so it needs no transport
/// exception in the Mac app and no system proxy can get in between.
struct LocalTransport: ExchangeTransport {
    private let remote: NWEndpoint?
    private let host: String

    init(endpoint: HubEndpoint) {
        switch endpoint {
        case .unixSocket(let path):
            // A longer path does not fit into the socket address.
            remote = path.utf8.count < 104 ? .unix(path: path) : nil
            host = "localhost"
        case .loopback(let url), .https(let url):
            let name = (url.host() ?? "").trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
            let port = UInt16(exactly: url.port ?? 80).flatMap(NWEndpoint.Port.init(rawValue:)) ?? .http
            remote = .hostPort(host: NWEndpoint.Host(name), port: port)
            host = (name.contains(":") ? "[\(name)]" : name) + ":\(port.rawValue)"
        }
    }

    func start(_ request: TransportRequest, on exchange: Exchange) throws(TransportError) {
        guard let remote else { throw .other("the socket path is too long") }
        guard let bytes = Self.requestBytes(request, host: host) else { throw .other("not a valid call") }
        let parameters = NWParameters.tcp
        parameters.preferNoProxies = true
        let connection = NWConnection(to: remote, using: parameters)
        exchange.onEnd { connection.cancel() }
        connection.stateUpdateHandler = { state in
            // "Waiting" would try again when the network changes. Here it means: nobody listens. A
            // failure comes through `receive`, after the bytes that arrived before it.
            if case .waiting(let error) = state { exchange.finish(TransportError(network: error)) }
        }
        connection.start(queue: DispatchQueue(label: "dev.cylinder.approver.hub"))
        // The other side may answer and close before it has read everything, so this is no failure yet.
        connection.send(content: bytes, completion: .contentProcessed { _ in })
        Self.receive(connection, HTTPResponseParser(), exchange)
    }

    private static func receive(_ connection: NWConnection, _ parser: HTTPResponseParser, _ exchange: Exchange) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, isComplete, error in
            var parser = parser
            do throws(HTTPResponseParser.Malformed) {
                var parts = try parser.feed(data ?? Data())
                if isComplete, error == nil { parts += try parser.close() }
                for part in parts {
                    switch part {
                    case .head(let status, let headers): exchange.receive(status: status, headers: headers)
                    case .body(let data): exchange.receive(data)
                    case .end: return exchange.finish()
                    }
                }
            } catch {
                return exchange.finish(.other("the answer is not HTTP: \(error.what)"))
            }
            if let error { return exchange.finish(TransportError(network: error)) }
            if isComplete { return exchange.finish(.connectionLost) }
            receive(connection, parser, exchange)
        }
    }

    /// `nil` when a part could be read as more than itself, for example a line break in a header.
    static func requestBytes(_ request: TransportRequest, host: String) -> Data? {
        let visible: (String) -> Bool = { $0.utf8.allSatisfy { (0x21...0x7E).contains($0) } }
        guard !request.method.isEmpty, visible(request.method), request.path.hasPrefix("/"), visible(request.path)
        else { return nil }
        var text = "\(request.method) \(request.path) HTTP/1.1\r\nHost: \(host)\r\nConnection: close\r\n"
        for (name, value) in request.headers.sorted(by: { $0.key < $1.key }) {
            guard !name.isEmpty, visible(name), !name.contains(":"),
                value.utf8.allSatisfy({ (0x20...0x7E).contains($0) })
            else { return nil }
            text += "\(name): \(value)\r\n"
        }
        if !request.body.isEmpty || !["GET", "DELETE"].contains(request.method) {
            text += "Content-Length: \(request.body.count)\r\n"
        }
        return Data((text + "\r\n").utf8) + request.body
    }
}

extension TransportError {
    init(network error: NWError) {
        guard case .posix(let code) = error else {
            self = .other(error.localizedDescription)
            return
        }
        switch code {
        // No socket file, or one left over from a hub that is gone.
        case .ECONNREFUSED, .ENOENT: self = .connectionRefused
        case .ETIMEDOUT, .EHOSTUNREACH, .EHOSTDOWN, .ENETUNREACH: self = .timedOut
        // A Unix socket that the other side closed is reported as "network down".
        case .ECONNRESET, .EPIPE, .ENOTCONN, .ECONNABORTED, .ENODATA, .ENETDOWN: self = .connectionLost
        case .ECANCELED: self = .cancelled
        default: self = .other(error.localizedDescription)
        }
    }
}

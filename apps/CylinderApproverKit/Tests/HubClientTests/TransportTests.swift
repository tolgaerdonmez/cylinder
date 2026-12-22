import ApprovalProtocol
import Foundation
import Synchronization
import Testing

@testable import HubClient

/// A listener on this machine that answers with raw bytes, so tests can cut, stall and break.
private final class RawServer: Sendable {
    typealias Handler = @Sendable (_ request: String, _ write: (String) -> Void) -> Void

    let endpoint: HubEndpoint
    /// Taken once: a second `close` would hit whoever got the number next.
    private let listener: Mutex<Int32?>
    private let path: String?

    init(unix: Bool, _ handler: @escaping Handler) throws {
        let descriptor = socket(unix ? AF_UNIX : AF_INET, SOCK_STREAM, 0)
        listener = Mutex(descriptor)
        if unix {
            // The usual temporary folder is too long for a socket path.
            let path = "/tmp/cy-\(UUID().uuidString.prefix(8)).sock"
            var address = sockaddr_un()
            address.sun_family = sa_family_t(AF_UNIX)
            withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
            try Self.bind(descriptor, &address)
            self.path = path
            endpoint = .unixSocket(path: path)
        } else {
            var address = sockaddr_in()
            address.sin_family = sa_family_t(AF_INET)
            address.sin_addr.s_addr = inet_addr("127.0.0.1")
            try Self.bind(descriptor, &address)
            var size = socklen_t(MemoryLayout<sockaddr_in>.size)
            withUnsafeMutablePointer(to: &address) { pointer in
                pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { _ = getsockname(descriptor, $0, &size) }
            }
            path = nil
            endpoint = .loopback(URL(string: "http://127.0.0.1:\(UInt16(bigEndian: address.sin_port))")!)
        }
        guard listen(descriptor, 16) == 0 else { throw POSIXError(.EIO) }
        Thread.detachNewThread { [weak self] in
            // The number is used only under the lock, so never after `stop` gave it back.
            while let self, let connection = self.listener.withLock({ $0.map(Self.nextConnection) }) {
                if connection >= 0 {
                    Thread.detachNewThread { Self.serve(connection, handler) }
                } else {
                    usleep(1000)
                }
            }
        }
    }

    deinit { stop() }

    /// Stops listening. The socket file stays, as after a crash.
    func stop() {
        let descriptor = listener.withLock { $0.take() }
        if let descriptor { close(descriptor) }
    }
    func removeFile() { if let path { unlink(path) } }

    /// Negative when nobody is waiting.
    private static func nextConnection(_ listener: Int32) -> Int32 {
        var ready = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
        return poll(&ready, 1, 0) > 0 ? accept(listener, nil, nil) : -1
    }

    private static func bind<T>(_ descriptor: Int32, _ address: inout T) throws {
        let size = socklen_t(MemoryLayout<T>.size)
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(descriptor, $0, size) }
        }
        guard result == 0 else { throw POSIXError(.EADDRINUSE) }
    }

    private static func serve(_ connection: Int32, _ handler: Handler) {
        var yes: Int32 = 1
        setsockopt(connection, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
        defer { close(connection) }
        var request = Data()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        while !isComplete(request) {
            let count = read(connection, &buffer, buffer.count)
            guard count > 0 else { return }
            request.append(contentsOf: buffer[..<count])
        }
        handler(String(decoding: request, as: UTF8.self)) { text in
            let bytes = Array(text.utf8)
            var sent = 0
            while sent < bytes.count {
                let count = bytes[sent...].withUnsafeBytes { write(connection, $0.baseAddress, $0.count) }
                guard count > 0 else { return }
                sent += count
            }
        }
    }

    private static func isComplete(_ request: Data) -> Bool {
        guard let end = request.firstRange(of: Data("\r\n\r\n".utf8)) else { return false }
        let head = String(decoding: request[..<end.lowerBound], as: UTF8.self).lowercased()
        let length = head.split(separator: "\r\n").first { $0.hasPrefix("content-length:") }
            .flatMap { Int($0.dropFirst(15).trimmingCharacters(in: .whitespaces)) }
        return request.count - end.upperBound >= length ?? 0
    }
}

@Suite(.timeLimit(.minutes(1))) struct TransportTests {
    enum Kind: CaseIterable { case socket, loopback, urlSession }

    /// The transport of `kind` to `server`. URLSession talks to the same loopback listener.
    private func transport(_ kind: Kind, _ server: RawServer) -> any HubTransport {
        guard kind == .urlSession, case .loopback(let url) = server.endpoint else {
            return HubTransports.transport(for: server.endpoint)
        }
        return URLSessionTransport(base: url)
    }

    private func error(_ transport: any HubTransport, _ request: TransportRequest) async -> TransportError? {
        do throws(TransportError) {
            _ = try await transport.send(request)
            return nil
        } catch {
            return error
        }
    }

    private func get(_ path: String = "/v1/info", timeout: Duration = .seconds(10)) -> TransportRequest {
        TransportRequest(method: "GET", path: path, timeout: timeout)
    }

    @Test func forEachEndpoint() {
        #expect(HubTransports.transport(for: .https(URL(string: "https://a.ts.net")!)) is URLSessionTransport)
        #expect(HubTransports.transport(for: .loopback(URL(string: "http://127.0.0.1:1")!)) is LocalTransport)
        #expect(HubTransports.transport(for: .unixSocket(path: "/x")) is LocalTransport)
    }

    @Test(arguments: Kind.allCases) func carriesACall(kind: Kind) async throws {
        let server = try RawServer(unix: kind == .socket) { request, write in
            // The echo shows what was on the wire.
            write("HTTP/1.1 409 Conflict\r\nX-Kind: a\r\nContent-Length: \(request.utf8.count)\r\n\r\n")
            write(request)
        }
        defer { server.removeFile() }
        let path = "/v1/requests/..%2Fx%C3%A4/decision?box=a%20b&c=%2B"
        let response = try await transport(kind, server).send(
            TransportRequest(
                method: "POST", path: path, headers: ["Cy-Time": "17", "Content-Type": "application/json"],
                body: Data(#"{"a":1}"#.utf8)))
        #expect(response.status == 409)
        #expect(response.headers.contains { $0.key.lowercased() == "x-kind" && $0.value == "a" })
        let echo = String(decoding: response.body, as: UTF8.self)
        // The path is signed, so not one character may change on the way.
        #expect(echo.hasPrefix("POST \(path) HTTP/1.1\r\n"))
        #expect(echo.contains("Cy-Time: 17\r\n"))
        #expect(echo.hasSuffix("\r\n\r\n" + #"{"a":1}"#))
        #expect(!echo.lowercased().contains("cookie"))
    }

    @Test(arguments: Kind.allCases) func redirectsAreNotFollowed(kind: Kind) async throws {
        let server = try RawServer(unix: kind == .socket) { request, write in
            let target = request.hasPrefix("GET /v1/info") ? "302 Found\r\nLocation: /elsewhere" : "200 OK"
            write("HTTP/1.1 \(target)\r\nSet-Cookie: a=b\r\nContent-Length: 0\r\n\r\n")
        }
        defer { server.removeFile() }
        #expect(try await transport(kind, server).send(get()).status == 302)
    }

    @Test(arguments: Kind.allCases) func streamsAsItArrives(kind: Kind) async throws {
        let go = DispatchSemaphore(value: 0)
        let server = try RawServer(unix: kind == .socket) { _, write in
            write("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            write("8\r\ndata: 1\n\r\n")
            go.wait()
            write("8\r\ndata: 2\n\r\n")
        }
        defer { server.removeFile() }
        // The time limit is for the first byte: the stream itself goes on longer.
        let stream = try await transport(kind, server).stream(get("/v1/events", timeout: .milliseconds(500)))
        #expect(stream.status == 200)
        #expect(stream.header("Content-Type") == "text/event-stream")
        var text = ""
        // URLSession takes a chunked body that breaks off for a complete one. The event stream
        // does not mind: for it every end is a lost connection.
        var end: (any Error)?
        do {
            for try await chunk in stream.body {
                text += String(decoding: chunk, as: UTF8.self)
                if text == "data: 1\n" {
                    try await Task.sleep(for: .milliseconds(700))
                    go.signal()
                }
            }
        } catch {
            end = error
        }
        #expect(end as? TransportError == (kind == .urlSession ? nil : .connectionLost))
        #expect(text == "data: 1\ndata: 2\n", "got \(text.debugDescription)")
    }

    @Test(arguments: Kind.allCases) func aCutAnswerIsAnError(kind: Kind) async throws {
        let server = try RawServer(unix: kind == .socket) { _, write in
            write("HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{}")
        }
        defer { server.removeFile() }
        #expect(await error(transport(kind, server), get()) == .connectionLost)
    }

    /// The end of the connection must not overtake the answer.
    @Test(arguments: Kind.allCases) func answersAndClosesAtOnce(kind: Kind) async throws {
        let server = try RawServer(unix: kind == .socket) { _, write in
            write("HTTP/1.1 200 OK\r\nContent-Length: 50000\r\n\r\n" + String(repeating: "x", count: 50_000))
        }
        defer { server.removeFile() }
        let transport = transport(kind, server)
        for _ in 0..<200 { #expect(try await transport.send(get()).body.count == 50_000) }
    }

    @Test(arguments: Kind.allCases) func silence(kind: Kind) async throws {
        let end = DispatchSemaphore(value: 0)
        let server = try RawServer(unix: kind == .socket) { request, write in
            if request.contains("/half") { write("HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{}") }
            end.wait()
        }
        defer {
            for _ in 0..<3 { end.signal() }
            server.removeFile()
        }
        let transport = transport(kind, server)
        #expect(await error(transport, get(timeout: .milliseconds(200))) == .timedOut)
        #expect(await error(transport, get("/half", timeout: .milliseconds(200))) == .timedOut)
        let call = Task { await error(transport, get()) }
        try await Task.sleep(for: .milliseconds(100))
        call.cancel()
        #expect(await call.value == .cancelled)
    }

    @Test(arguments: Kind.allCases) func nobodyListens(kind: Kind) async throws {
        let server = try RawServer(unix: kind == .socket) { _, _ in }
        let transport = transport(kind, server)
        server.stop()
        #expect(await error(transport, get()) == .connectionRefused)
        server.removeFile()
        if kind == .socket { #expect(await error(transport, get()) == .connectionRefused) }
    }

    @Test func noSecureConnection() async throws {
        let server = try RawServer(unix: false) { _, _ in }
        guard case .loopback(let url) = server.endpoint else { return }
        let transport = URLSessionTransport(base: URL(string: "https://127.0.0.1:\(url.port!)")!)
        let got = await error(transport, get(timeout: .seconds(1)))
        // A listener that does not speak TLS never gets a call and never counts as an answer.
        #expect(got != nil)
    }

    @Test func localRefusesWhatCouldBeReadAsMore() {
        let request = { (method: String, path: String, headers: [String: String]) in
            LocalTransport.requestBytes(
                TransportRequest(method: method, path: path, headers: headers), host: "localhost")
        }
        #expect(request("GET", "/v1/info", ["A": "b"]) != nil)
        #expect(request("GET", "v1/info", [:]) == nil)
        #expect(request("GET", "/v1/info HTTP/1.1\r\nX: 1", [:]) == nil)
        #expect(request("GET", "/v1", ["A": "b\r\nX: 1"]) == nil)
        #expect(request("GET", "/v1", ["A\r\nX": "1"]) == nil)
        #expect(request("G ET", "/v1", [:]) == nil)
    }

    @Test func aSocketPathThatDoesNotFit() async {
        let transport = HubTransports.transport(for: .unixSocket(path: "/" + String(repeating: "a", count: 200)))
        #expect(await error(transport, get()) == .other("the socket path is too long"))
    }

    @Test func tooLargeAnAnswer() async throws {
        let server = try RawServer(unix: true) { _, write in
            write("HTTP/1.1 200 OK\r\n\r\n")
            let block = String(repeating: "x", count: 1 << 20)
            for _ in 0..<40 { write(block) }
        }
        defer { server.removeFile() }
        guard case .other = await error(transport(.socket, server), get()) else {
            Issue.record("a body without an end was read")
            return
        }
    }
}

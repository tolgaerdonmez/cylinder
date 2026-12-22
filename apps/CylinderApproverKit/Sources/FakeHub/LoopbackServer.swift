// HTTP/1.1 on 127.0.0.1 in front of the in-process transport. One call per connection, which every
// client accepts and which keeps the parser small.
import Foundation
import HubClient
import Network

enum LoopbackServer {
    private enum Event {
        case ready(UInt16)
        case connection(NWConnection)
    }

    static func serve(
        _ hub: any HubTransport, port: UInt16, onReady: @Sendable (UInt16) async -> Void
    ) async throws {
        let parameters = NWParameters.tcp
        // Bound to loopback: other machines cannot reach it, and macOS asks no firewall question.
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!)
        parameters.allowLocalEndpointReuse = true
        let listener = try NWListener(using: parameters)
        let queue = DispatchQueue(label: "fake-hub")
        let events = AsyncThrowingStream<Event, any Error> { events in
            listener.stateUpdateHandler = { [weak listener] state in
                switch state {
                case .ready: events.yield(.ready(listener?.port?.rawValue ?? port))
                case .failed(let error), .waiting(let error): events.finish(throwing: error)
                case .cancelled: events.finish()
                default: break
                }
            }
            listener.newConnectionHandler = { events.yield(.connection($0)) }
            events.onTermination = { _ in listener.cancel() }
            listener.start(queue: queue)
        }
        try await withThrowingDiscardingTaskGroup { group in
            for try await event in events {
                switch event {
                case .ready(let port): await onReady(port)
                case .connection(let connection):
                    connection.start(queue: queue)
                    group.addTask { await answer(connection, hub) }
                }
            }
            group.cancelAll()
        }
    }

    private static func answer(_ connection: NWConnection, _ hub: any HubTransport) async {
        defer { connection.cancel() }
        guard let call = await read(connection) else {
            let refused = Refused.invalid("not a call this server reads").response
            await connection.write(head(refused.status, refused.headers, length: refused.body.count) + refused.body)
            return
        }
        await withTaskGroup(of: Void.self) { group in
            // Whichever is first: the answer is complete, or the client went away.
            group.addTask { await respond(to: call, on: connection, hub) }
            group.addTask { await connection.untilClosed() }
            await group.next()
            group.cancelAll()
        }
    }

    private static func respond(to call: TransportRequest, on connection: NWConnection, _ hub: any HubTransport) async {
        // A transport error is a broken connection: nothing is written.
        if call.path.hasPrefix("/v1/events") {
            guard let stream = try? await hub.stream(call) else { return }
            guard await connection.write(head(stream.status, stream.headers, length: nil)) else { return }
            do {
                for try await chunk in stream.body { guard await connection.write(chunk) else { return } }
            } catch { return }
        } else {
            guard let response = try? await hub.send(call) else { return }
            await connection.write(head(response.status, response.headers, length: response.body.count) + response.body)
        }
        await connection.finish()
    }

    private static func head(_ status: Int, _ headers: [String: String], length: Int?) -> Data {
        var lines = ["HTTP/1.1 \(status) \(HTTPURLResponse.localizedString(forStatusCode: status))"]
        lines += headers.map { "\($0.key): \($0.value)" }
        if let length, status != 204 { lines.append("Content-Length: \(length)") }
        return Data((lines + ["Connection: close", "", ""]).joined(separator: "\r\n").utf8)
    }

    // MARK: Reading

    private static let longestHead = 32_768
    private static let longestBody = 65_536

    /// `nil` for anything but one well-formed call within the limits.
    private static func read(_ connection: NWConnection) async -> TransportRequest? {
        var buffer = Data()
        let end = Data("\r\n\r\n".utf8)
        while true {
            if let found = buffer.range(of: end) {
                guard let (method, path, headers) = parse(buffer[..<found.lowerBound]) else { return nil }
                // A body of unknown length is not needed by any client here.
                guard headers["transfer-encoding"] == nil, let length = Int(headers["content-length"] ?? "0"),
                    (0...longestBody).contains(length)
                else { return nil }
                var body = Data(buffer[found.upperBound...])
                while body.count < length {
                    guard let more = await connection.read() else { return nil }
                    body += more
                }
                return TransportRequest(method: method, path: path, headers: headers, body: body.prefix(length))
            }
            guard buffer.count <= longestHead, let more = await connection.read() else { return nil }
            buffer += more
        }
    }

    static func parse(_ head: Data) -> (method: String, path: String, headers: [String: String])? {
        guard let text = String(data: head, encoding: .utf8) else { return nil }
        let lines = text.components(separatedBy: "\r\n")
        let start = lines[0].split(separator: " ", omittingEmptySubsequences: false)
        guard start.count == 3, start[1].hasPrefix("/"), start[2].hasPrefix("HTTP/1.") else { return nil }
        var headers: [String: String] = [:]
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { return nil }
            headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        return (String(start[0]), String(start[1]), headers)
    }
}

extension NWConnection {
    /// The next bytes, `nil` at the end or after an error.
    fileprivate func read() async -> Data? {
        await withTaskCancellationHandler {
            await withCheckedContinuation { done in
                receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, _, _ in
                    done.resume(returning: data.flatMap { $0.isEmpty ? nil : $0 })
                }
            }
        } onCancel: {
            cancel()
        }
    }

    fileprivate func untilClosed() async { while await read() != nil {} }

    @discardableResult
    fileprivate func write(_ data: Data) async -> Bool {
        await withCheckedContinuation { done in
            send(content: data, completion: .contentProcessed { done.resume(returning: $0 == nil) })
        }
    }

    /// Everything written so far arrives before the connection ends.
    fileprivate func finish() async {
        await withCheckedContinuation { done in
            send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
                done.resume()
            })
        }
    }
}

import Foundation
import Synchronization

/// One HTTP call in flight. The code that owns the connection reports what arrives, in order; the
/// caller awaits the head and then reads the body. Every way of ending goes through `finish`.
final class Exchange: Sendable {
    /// More than any answer of the contract: 200 requests of 64 KiB with their signed bytes.
    static let largestAnswer = 32 << 20
    /// Chunks waiting for a reader. A stream nobody reads is cut instead of filling the memory.
    private static let mostWaiting = 4096

    private typealias Waiter = CheckedContinuation<Result<TransportStream, TransportError>, Never>

    private struct State {
        var head: Result<TransportStream, TransportError>?
        var waiter: Waiter?
    }

    private let state = Mutex(State())
    private let body: AsyncThrowingStream<Data, any Error>
    private let output: AsyncThrowingStream<Data, any Error>.Continuation

    init() {
        (body, output) = AsyncThrowingStream.makeStream(bufferingPolicy: .bufferingOldest(Self.mostWaiting))
    }

    /// `close` runs once, when the call has ended for any reason.
    func onEnd(_ close: @escaping @Sendable () -> Void) {
        output.onTermination = { _ in close() }
    }

    func receive(status: Int, headers: [String: String]) {
        settle(.success(TransportStream(status: status, headers: headers, body: body)))
    }

    func receive(_ data: Data) {
        guard !data.isEmpty else { return }
        if case .dropped = output.yield(data) { finish(.other("the answer came faster than it was read")) }
    }

    /// Ends the call. Without an error the body is complete. Only the first end counts.
    func finish(_ error: TransportError? = nil) {
        settle(.failure(error ?? .connectionLost))
        output.finish(throwing: error)
    }

    /// Waits for status and headers.
    func head(within timeout: Duration) async throws(TransportError) -> TransportStream {
        let timer = expire(after: timeout)
        defer { timer.cancel() }
        let result = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                let known = state.withLock { state in
                    if state.head == nil { state.waiter = continuation }
                    return state.head
                }
                if let known { continuation.resume(returning: known) }
            }
        } onCancel: {
            finish(.cancelled)
        }
        return try result.get()
    }

    /// Waits for the whole answer: `timeout` for the head, and once more for the body.
    func response(within timeout: Duration) async throws(TransportError) -> TransportResponse {
        let head = try await head(within: timeout)
        let timer = expire(after: timeout)
        defer { timer.cancel() }
        let body = try await head.collectBody()
        return TransportResponse(status: head.status, headers: head.headers, body: body)
    }

    private func expire(after timeout: Duration) -> Task<Void, Never> {
        Task {
            try? await Task.sleep(for: timeout)
            if !Task.isCancelled { finish(.timedOut) }
        }
    }

    private func settle(_ result: Result<TransportStream, TransportError>) {
        let waiter = state.withLock { state in
            guard state.head == nil else { return nil as Waiter? }
            state.head = result
            defer { state.waiter = nil }
            return state.waiter
        }
        waiter?.resume(returning: result)
    }
}

extension TransportStream {
    /// The complete body. Never returns a part of one.
    func collectBody(limit: Int = Exchange.largestAnswer) async throws(TransportError) -> Data {
        var data = Data()
        do {
            for try await chunk in body {
                guard data.count + chunk.count <= limit else { throw TransportError.other("the answer is too large") }
                data.append(chunk)
            }
        } catch let error as TransportError {
            throw error
        } catch {
            throw .other(String(describing: error))
        }
        // A cancelled iteration ends like a complete one.
        if Task.isCancelled { throw .cancelled }
        return data
    }
}

/// A transport that puts each call on its own `Exchange`.
protocol ExchangeTransport: HubTransport {
    /// Starts the call and reports to `exchange`. Sets `onEnd` before anything can arrive.
    func start(_ request: TransportRequest, on exchange: Exchange) throws(TransportError)
}

extension ExchangeTransport {
    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse {
        let exchange = Exchange()
        try start(request, on: exchange)
        return try await exchange.response(within: request.timeout)
    }

    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream {
        let exchange = Exchange()
        try start(request, on: exchange)
        return try await exchange.head(within: request.timeout)
    }
}

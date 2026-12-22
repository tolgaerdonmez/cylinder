import Foundation

/// HTTPS to the tailnet name of the hub.
final class URLSessionTransport: ExchangeTransport {
    private let base: URL
    private let session: URLSession

    init(base: URL) {
        self.base = base
        // Nothing of a call is stored: no cookies, no cache, no credentials.
        let configuration = URLSessionConfiguration.ephemeral
        configuration.urlCache = nil
        configuration.httpCookieStorage = nil
        configuration.urlCredentialStorage = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.waitsForConnectivity = false
        // The tailnet is reached directly. A system proxy could not reach it.
        configuration.connectionProxyDictionary = [:]
        configuration.timeoutIntervalForRequest = Self.noTimeout
        session = URLSession(configuration: configuration)
    }

    deinit { session.finishTasksAndInvalidate() }

    /// `Exchange` keeps the time: URLSession's own limit would also end an event stream that is
    /// quiet between two pings.
    private static let noTimeout: TimeInterval = 86_400

    static func urlRequest(_ request: TransportRequest, base: URL) -> URLRequest? {
        guard request.path.hasPrefix("/"),
            let url = URL(string: base.absoluteString + request.path, encodingInvalidCharacters: false)
        else { return nil }
        var result = URLRequest(url: url)
        result.httpMethod = request.method
        result.httpShouldHandleCookies = false
        for (name, value) in request.headers { result.setValue(value, forHTTPHeaderField: name) }
        if !request.body.isEmpty { result.httpBody = request.body }
        return result
    }

    func start(_ request: TransportRequest, on exchange: Exchange) throws(TransportError) {
        guard var urlRequest = Self.urlRequest(request, base: base) else { throw .other("not a valid path") }
        urlRequest.timeoutInterval = Self.noTimeout
        let task = session.dataTask(with: urlRequest)
        task.delegate = Delegate(exchange)
        exchange.onEnd { task.cancel() }
        task.resume()
    }

    private final class Delegate: NSObject, URLSessionDataDelegate {
        private let exchange: Exchange
        init(_ exchange: Exchange) { self.exchange = exchange }

        func urlSession(
            _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
            completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
        ) {
            guard let http = response as? HTTPURLResponse else {
                exchange.finish(.other("not an HTTP answer"))
                return completionHandler(.cancel)
            }
            var headers: [String: String] = [:]
            for (name, value) in http.allHeaderFields {
                if let name = name as? String, let value = value as? String { headers[name] = value }
            }
            exchange.receive(status: http.statusCode, headers: headers)
            completionHandler(.allow)
        }

        func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
            exchange.receive(data)
        }

        /// Never followed: the address changes only by an owner-signed roster.
        func urlSession(
            _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
            exchange.finish(error.map(TransportError.init(urlSession:)))
        }
    }
}

extension TransportError {
    init(urlSession error: any Error) {
        guard let error = error as? URLError else {
            self = .other(error.localizedDescription)
            return
        }
        switch error.code {
        case .cannotFindHost, .dnsLookupFailed:
            self = .nameNotResolved
        case .timedOut:
            self = .timedOut
        case .cannotConnectToHost:
            // The same code for "refused" and for "no route". Only a refusal means that the
            // machine is there; everything else is silence.
            self = Self.posixCode(error) == ECONNREFUSED ? .connectionRefused : .timedOut
        case .networkConnectionLost:
            self = .connectionLost
        case .notConnectedToInternet, .dataNotAllowed, .internationalRoamingOff, .callIsActive:
            self = .offline
        case .cancelled:
            self = .cancelled
        case .secureConnectionFailed, .serverCertificateHasBadDate, .serverCertificateUntrusted,
            .serverCertificateHasUnknownRoot, .serverCertificateNotYetValid, .clientCertificateRejected,
            .clientCertificateRequired, .appTransportSecurityRequiresSecureConnection:
            self = .tls(error.localizedDescription)
        default:
            self = .other(error.localizedDescription)
        }
    }

    /// The error of the socket below, which URLSession keeps in one of two places.
    private static func posixCode(_ error: any Error) -> Int32? {
        let error = error as NSError
        if error.domain == NSPOSIXErrorDomain { return Int32(exactly: error.code) }
        // Domain 1 is kCFStreamErrorDomainPOSIX.
        if error.userInfo["_kCFStreamErrorDomainKey"] as? Int == 1,
            let code = error.userInfo["_kCFStreamErrorCodeKey"] as? Int
        {
            return Int32(exactly: code)
        }
        return (error.userInfo[NSUnderlyingErrorKey] as? any Error).flatMap(posixCode)
    }
}

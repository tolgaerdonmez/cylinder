// Placeholders behind API.swift. Step 4 (HubClient) replaces them with the real code in their own
// files and deletes this file.
import ApprovalProtocol
import Foundation

private let unbuilt = TransportError.other("not built yet: the hub client")

enum HubEndpointImplementation {
    static func parse(_ address: String, platform: DevicePlatform) throws(HubEndpointError) -> HubEndpoint {
        throw .malformed
    }
}

enum HubTransportsImplementation {
    static func transport(for endpoint: HubEndpoint) -> any HubTransport { UnbuiltTransport() }
}

private struct UnbuiltTransport: HubTransport {
    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse { throw unbuilt }
    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream { throw unbuilt }
}

enum HubClientsImplementation {
    static func client(
        endpoint: HubEndpoint, transport: any HubTransport, identity: HubIdentity?,
        now: @escaping @Sendable () -> UnixMs
    ) -> any HubAPI { UnbuiltClient() }
}

private struct UnbuiltClient: HubAPI {
    private var error: HubError { .transport(unbuilt) }
    func info() async throws -> HubInfo { throw error }
    func claim(_ claim: PairingClaim, pairing id: String) async throws -> PairingStatus { throw error }
    func pairingStatus(_ id: String, waitSeconds: Int) async throws -> PairingStatus { throw error }
    func summary(since: Int64?, waitSeconds: Int?) async throws -> HubSummary { throw error }
    func backgroundSummaryRequest(since: Int64, waitSeconds: Int, validUntil: UnixMs) async throws -> URLRequest {
        throw error
    }
    func requests(_ query: RequestQuery) async throws -> RequestPage { throw error }
    func request(_ id: String) async throws -> HubRequest { throw error }
    func decide(_ id: String, _ decision: SignedObject) async throws -> HubRequest { throw error }
    func activity(_ query: ActivityQuery) async throws -> ActivityPage { throw error }
    func activityStats(days: Int, box: String?) async throws -> ActivityStats { throw error }
    func grants(_ query: GrantQuery) async throws -> GrantPage { throw error }
    func grant(_ ref: GrantRef) async throws -> HubGrant { throw error }
    func send(command: SignedObject) async throws -> CommandStatus { throw error }
    func commandStatus(_ id: String) async throws -> CommandStatus { throw error }
    func updates(after seq: Int64?) -> AsyncStream<HubUpdate> {
        AsyncStream { continuation in
            continuation.yield(.disconnected(error, retryIn: nil))
            continuation.finish()
        }
    }
    func roster() async throws -> RosterAnswer { throw error }
    func devices() async throws -> DeviceList { throw error }
    func removeThisDevice() async throws { throw error }
    func setPushTarget(_ target: PushTarget) async throws { throw error }
    func removePushTarget() async throws { throw error }
}

enum ReachabilityImplementation {
    static func problem(
        for error: HubError, endpoint: HubEndpoint, hasTailnetAddress: Bool, deviceTime: UnixMs
    ) -> HubProblem? { .other("not built yet: reachability") }

    static func hasTailnetAddress() -> Bool { false }
}

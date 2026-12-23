// The frozen interface of FakeHub: the app-facing half of `cylinder-hub/1` for tests and
// development, with software owner, box and device keys. Not linked by any app.
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient

/// A named situation the fake can be put into. `fake-hub --scene <name>` takes the raw value.
public enum FakeScene: String, Sendable, CaseIterable {
    /// Nothing pending, some grants running.
    case quiet
    /// A strong and a word request.
    case twoPending = "two-pending"
    case strongOnly = "strong-only"
    /// Every decision answers `already_decided` with another device's resolution.
    case decidedElsewhere = "decided-elsewhere"
    /// An orchestrator decides the `word` requests: one by itself ten seconds after the scene starts,
    /// the other just before any answer to it. The strong one stays the owner's.
    case orchestratorFirst = "orchestrator-first"
    case expired
    /// Decisions answer `submitted`; the box then refuses.
    case submittedThenRefused = "submitted-then-refused"
    case revoked
    case clockSkew = "clock-skew"
    case tooOld = "too-old"
    /// Requests that no box signed as they are listed: another key, changed bytes, another id, a box
    /// that is not in the roster, a body that is no request.
    case forgedRequest = "forged-request"
    /// Requests that a box did sign and that mislead: a friendly explanation for an admin
    /// permission, false claims, a list row that lies, a kind this app does not know, and direction
    /// characters, which make a request unreadable.
    case hostile
    /// A running job asks for more (contract 1.9): with a command, without one, and with a command
    /// written to mislead. A box takes the picked scope.
    case jobAsks = "job-asks"
    /// The same on a hub of before contract 1.9: it refuses a decision that names a scope or a list
    /// of capabilities.
    case jobAsksOldHub = "job-asks-old-hub"
    /// Requests that can be approved in part (contract 1.11), a strong and a harmless one, and one
    /// that takes only everything.
    case inPart = "in-part"
    /// A newer roster adds an approver device.
    case newDevice = "new-device"
    /// 8000 activity rows.
    case busyDay = "busy-day"
    /// A strong and a word request. When an answer is to be taken back, the box has just counted it.
    case undoTooLate = "undo-too-late"
}

/// The fake hub, its owner and its boxes in one state machine. Checks device signatures as the
/// contract requires.
public protocol FakeHubControlling: Sendable {
    /// The in-process transport for `HubClients.client(endpoint:transport:…)`.
    var transport: any HubTransport { get }
    var ownerKey: PublicKey { get async }

    /// Resets the state to the scene. Paired devices stay paired.
    func enter(_ scene: FakeScene) async

    /// Opens an offer like `cy device pair`. `hub` is the base address to put into the link.
    func openPairing(hub: String) async -> PairingOffer
    /// The owner's answer on the Mac. The new roster holds the device with `tiers`.
    func confirmPairing(_ id: String, tiers: [Tier]) async throws
    func rejectPairing(_ id: String) async throws
    /// The owner removes a device, like `cy device remove`.
    func removeDevice(_ id: String) async throws

    /// A box signs a request and hands it in, also one a real box would not sign. A request with an
    /// id the hub has replaces it. Returns the hub's row. `SampleRequest` has believable ones.
    func addRequest(_ request: ApprovalRequest) async throws -> HubRequest
    /// The requester gives up, the request runs out, or the owner's other device decides it.
    func resolve(_ requestID: String, as state: RequestState) async throws

    /// An orchestrator decides a waiting `word` request in its own name (contract 1.9).
    func orchestratorDecides(_ requestID: String, _ verdict: DecisionVerdict, reason: String) async throws

    /// Moves the fake's clock.
    func advance(by duration: Duration) async
    /// Makes the next `count` calls fail in the transport, after the hub has handled them if
    /// `afterHandling`. For "the answer got lost, send the same decision again".
    func failNextCalls(_ count: Int, with error: TransportError, afterHandling: Bool) async

    /// Every decision and command body that arrived, in order, repeats included.
    var receivedDecisions: [SignedObject] { get async }
    var receivedCommands: [SignedObject] { get async }
}

public enum FakeHubs {
    /// `now` is the start of the fake's clock. `holdMs`: how long the boxes hold a decision of a scene's
    /// request, 1000 to 30000, or 0 for boxes that apply it at once. A request handed in says it itself.
    public static func make(
        scene: FakeScene, now: UnixMs = UnixMs(Date()), holdMs: Int64 = 6000
    ) -> any FakeHubControlling {
        FakeHubsImplementation.make(scene: scene, now: now, holdMs: holdMs)
    }

    /// Serves `hub` on `127.0.0.1` until the task is cancelled. Port 0 picks a free one.
    /// `onReady` gets the port.
    public static func serve(
        _ hub: any FakeHubControlling, port: UInt16, onReady: @Sendable (UInt16) async -> Void
    ) async throws {
        try await FakeHubsImplementation.serve(hub, port: port, onReady: onReady)
    }
}

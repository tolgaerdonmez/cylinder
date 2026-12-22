// The frozen interface of FakeHub: the app-facing half of `cylinder-hub/1` for tests and
// development, with software owner, box and device keys. Not linked by any app. Ask the owner of
// the scaffold step before you change a declaration.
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
    case expired
    /// Decisions answer `submitted`; the box then refuses.
    case submittedThenRefused = "submitted-then-refused"
    case revoked
    case clockSkew = "clock-skew"
    case tooOld = "too-old"
    /// A request signed by a key that is not in the roster.
    case forgedRequest = "forged-request"
    /// A newer roster adds an approver device.
    case newDevice = "new-device"
    /// 8000 activity rows.
    case busyDay = "busy-day"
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

    /// A box signs a request and hands it in. Returns the hub's row.
    func addRequest(_ request: ApprovalRequest) async throws -> HubRequest
    /// The requester gives up, or the request runs out.
    func resolve(_ requestID: String, as state: RequestState) async throws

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
    /// `now` is the start of the fake's clock.
    public static func make(scene: FakeScene, now: UnixMs = UnixMs(Date())) -> any FakeHubControlling {
        FakeHubsImplementation.make(scene: scene, now: now)
    }

    /// Serves `hub` on `127.0.0.1` until the task is cancelled. Port 0 picks a free one.
    /// `onReady` gets the port.
    public static func serve(
        _ hub: any FakeHubControlling, port: UInt16, onReady: @Sendable (UInt16) async -> Void
    ) async throws {
        try await FakeHubsImplementation.serve(hub, port: port, onReady: onReady)
    }
}

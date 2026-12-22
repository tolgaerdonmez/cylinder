import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import Observation

@MainActor
@Observable
final class PairingFlow: PairingProviding {
    private(set) var phase: PairingPhase = .idle

    @ObservationIgnored private let link: HubLink
    /// Whether an offer may be taken: this device is known to be unpaired.
    @ObservationIgnored var isUnpaired: () -> Bool = { false }
    /// Stores the new pairing and starts to use it.
    @ObservationIgnored var onPaired: (any DeviceKeys, PairingTrust) async throws(KeyError) -> Void = {
        (_, _) async throws(KeyError) in
    }
    @ObservationIgnored private var offer: (PairingOffer, HubEndpoint, OfferModel)?
    @ObservationIgnored private var claiming: Task<Result<Void, Failed>, Never>?
    /// Rises with every link and every cancel, so an old run cannot change the screen.
    @ObservationIgnored private var run = 0

    private struct Failed: Error { let failure: PairingFailure }

    init(_ link: HubLink) { self.link = link }

    private var isBusy: Bool {
        switch phase {
        case .claiming, .keyCheck: true
        default: false
        }
    }

    func open(link text: String, source: PairingLinkSource) async {
        guard isUnpaired(), !isBusy else { return }
        run += 1
        let run = run
        offer = nil
        let parsed: PairingOffer
        do { parsed = try PairingOffer.parse(text.trimmingCharacters(in: .whitespacesAndNewlines)) } catch {
            phase = .failed(.badLink(error))
            return
        }
        guard !parsed.isExpired(at: UnixMs(link.now)) else {
            phase = .failed(.offerExpired)
            return
        }
        guard let endpoint = try? HubEndpoint.parse(parsed.hub, platform: link.configuration.platform) else {
            phase = .failed(.addressNotAllowed(parsed.hub))
            return
        }
        let presence = await link.configuration.keyStore.presenceAvailability()
        guard run == self.run else { return }
        guard presence != .unavailable else {
            phase = .failed(.noPresence)
            return
        }
        let model = OfferModel(
            hubAddress: endpoint.description, ownerFingerprint: parsed.ownerFingerprint,
            expiresAt: parsed.expiresAt.date, source: source, presence: presence)
        offer = (parsed, endpoint, model)
        phase = .offered(model)
    }

    func accept(deviceName: String, presence: DevicePresence) async {
        guard isUnpaired(), case .offered(let shown) = phase, let (offer, endpoint, model) = offer, model == shown,
            DeviceName.isAllowed(deviceName)
        else { return }
        guard !offer.isExpired(at: UnixMs(link.now)) else {
            phase = .failed(.offerExpired)
            return
        }
        guard Self.isAllowed(presence, model.presence) else {
            phase = .failed(.noPresence)
            return
        }
        let run = run
        phase = .claiming
        let task = Task { () -> Result<Void, Failed> in
            do throws(Failed) {
                return .success(try await claim(offer, at: endpoint, name: deviceName, presence: presence, run: run))
            } catch {
                return .failure(error)
            }
        }
        claiming = task
        let result = await task.value
        guard run == self.run else { return }
        claiming = nil
        self.offer = nil
        switch result {
        case .success: phase = .paired
        case .failure(let error): phase = .failed(error.failure)
        }
    }

    func cancel() async {
        run += 1
        claiming?.cancel()
        claiming = nil
        offer = nil
        phase = .idle
    }

    /// The passcode only where there is no biometry, and never nothing outside a debug build.
    private static func isAllowed(_ presence: DevicePresence, _ available: PresenceAvailability) -> Bool {
        switch available {
        case .biometry: presence == .biometry
        case .passcodeOnly: presence == .passcode
        case .softwareOnly: true
        case .unavailable: false
        }
    }

    // MARK: Steps

    private func claim(
        _ offer: PairingOffer, at endpoint: HubEndpoint, name: String, presence: DevicePresence, run: Int
    ) async throws(Failed) {
        let configuration = link.configuration
        let keys: any DeviceKeys
        let claim: PairingClaim
        let words: [String]
        do {
            keys = try await configuration.keyStore.makeKeys(presence: presence)
            words = try KeyCheckWords.words(for: keys.publicKeys)
            // The owner sees no prompt for a claim that every hub would refuse.
            let model = PlainLine.isAllowed(configuration.deviceModel, atMost: 64) ? configuration.deviceModel : ""
            claim = try await PairingClaim.make(
                offer: offer, name: name, platform: configuration.platform, model: model, kem: keys.publicKeys.kem,
                presence: presence, auth: keys.auth,
                decide: keys.decide(prompt: PresencePrompt(reason: "pair this device as an approver")))
        } catch {
            switch error as? KeyError {
            case .presenceCancelled: throw Failed(failure: .presenceCancelled)
            case .presenceUnavailable: throw Failed(failure: .noPresence)
            case let error?: throw Failed(failure: .keys(error))
            case nil: throw Failed(failure: .keys(.other("\(error)")))
            }
        }
        guard let deviceID = keys.publicKeys.auth.deviceID else { throw Failed(failure: .keys(.other("a bad key"))) }
        try await send(claim, offer, link.client(endpoint, identity: nil), endpoint)
        guard !Task.isCancelled, run == self.run else { throw Failed(failure: .hub(.other("Stopped."))) }
        phase = .keyCheck(words: words, ownerFingerprint: offer.ownerFingerprint, expiresAt: offer.expiresAt.date)

        let api = link.client(endpoint, identity: HubIdentity(deviceID: deviceID, auth: keys.auth))
        let status = try await answer(of: offer, api, endpoint)
        let trust = try trust(status, offer, keys, deviceID)
        guard !Task.isCancelled, run == self.run else { throw Failed(failure: .hub(.other("Stopped."))) }
        do { try await onPaired(keys, trust) } catch { throw Failed(failure: .keys(error)) }
    }

    /// Sends the claim, and the same one again when the answer got lost.
    private func send(
        _ claim: PairingClaim, _ offer: PairingOffer, _ api: any HubAPI, _ endpoint: HubEndpoint
    ) async throws(Failed) {
        var mayHaveArrived = false
        for attempt in 0... {
            do {
                _ = try await api.claim(claim, pairing: offer.id)
                return
            } catch {
                let failure = link.failure(error, at: endpoint)
                switch failure.refusal?.code {
                // Perhaps our own claim, whose answer was lost. The wait that follows is signed with
                // the new key and tells.
                case .alreadyDecided? where mayHaveArrived: return
                case .alreadyDecided?: throw Failed(failure: .offerUsed)
                case .expired?, .notFound?: throw Failed(failure: .offerExpired)
                case .pairingRejected?: throw Failed(failure: .rejected)
                default: break
                }
                guard failure.mayHaveArrived, attempt < 2, !Task.isCancelled else {
                    throw Failed(failure: .hub(failure.problem))
                }
                mayHaveArrived = true
                try? await Task.sleep(for: link.pace.pairing)
            }
        }
    }

    /// Waits until the owner answered on the Mac. A lost connection is no answer.
    private func answer(
        of offer: PairingOffer, _ api: any HubAPI, _ endpoint: HubEndpoint
    ) async throws(Failed) -> PairingStatus {
        while true {
            // One more look after the end: the owner may have answered in the last second.
            let isLast = offer.isExpired(at: UnixMs(link.now))
            do {
                let status = try await api.pairingStatus(offer.id, waitSeconds: isLast ? 0 : 25)
                switch status.state {
                case .confirmed: return status
                case .rejected: throw Failed(failure: .rejected)
                case .expired: throw Failed(failure: .offerExpired)
                default: break
                }
            } catch let failed as Failed {
                throw failed
            } catch {
                let failure = link.failure(error, at: endpoint)
                switch failure.refusal?.code {
                case .pairingRejected?: throw Failed(failure: .rejected)
                case .expired?: throw Failed(failure: .offerExpired)
                case .unauthenticated?, .notFound?: throw Failed(failure: .offerUsed)
                case .rateLimited?: break
                case let code?:
                    if (failure.refusal?.status ?? 0) < 500 || code == .deviceRevoked {
                        throw Failed(failure: .hub(failure.problem))
                    }
                case nil:
                    if isLast || Task.isCancelled { throw Failed(failure: .hub(failure.problem)) }
                }
            }
            guard !isLast, !Task.isCancelled else { throw Failed(failure: .offerExpired) }
            try? await Task.sleep(for: link.pace.pairing)
        }
    }

    /// Pins the owner's key: only the one the code named, with a roster it signed that lists the very
    /// keys made here.
    private func trust(
        _ status: PairingStatus, _ offer: PairingOffer, _ keys: any DeviceKeys, _ deviceID: String
    ) throws(Failed) -> PairingTrust {
        guard let owner = status.ownerKey, let signed = status.roster, owner.fingerprint == offer.ownerFingerprint,
            let roster = try? Verifier.roster(signed, pinnedOwner: owner, heldVersion: nil).roster,
            let me = roster.device(id: deviceID), me.authKey == keys.publicKeys.auth,
            me.decideKey == keys.publicKeys.decide
        else { throw Failed(failure: .ownerMismatch) }
        return PairingTrust(
            deviceID: deviceID, deviceName: me.name, ownerKey: owner, roster: signed, rosterVersion: roster.version,
            hubURLs: HubLink.addresses(paired: [offer.hub], roster: roster, platform: link.configuration.platform))
    }
}

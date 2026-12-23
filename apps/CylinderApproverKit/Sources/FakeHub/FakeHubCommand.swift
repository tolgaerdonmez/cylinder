import ApprovalProtocol
import Foundation

/// The `fake-hub` command: the fake on a local port, steered by lines on standard input.
public enum FakeHubCommand {
    static let usage = """
        fake-hub: a pretend cylinder hub for developing the approver apps

          --scene <name>       the scene to start in (two-pending)
          --port <n>           the port on 127.0.0.1 (7727); 0 picks a free one
          --hub <address>      the address for the pairing link, if the app reaches the hub under another one
          --tiers <list>       what a paired device may decide (word,strong)
          --hold-ms <n>        how long the boxes hold an answer (6000), 1000 to 30000; 0 for boxes that do not
          --yes                confirm every pairing without asking
          --help               this text

        scenes:   \(FakeScene.allCases.map(\.rawValue).joined(separator: ", "))
        requests: \(SampleRequest.allCases.map(\.rawValue).joined(separator: ", "))

        """

    static let help = """
        Type a scene to change to it, or:
          request <name>   a new request arrives        pair       a new pairing link
          yes, no          answer a waiting device      remove     remove the paired devices
          decisions        what the devices answered    commands   what else they sent
          help, quit
          orchestrator <request id>                     the orchestrator approves it
        """

    struct Options: Equatable {
        var scene = FakeScene.twoPending
        var port: UInt16 = 7727
        var hub: String?
        var tiers: [Tier] = [.word, .strong]
        var confirms = false
        var holdMs: Int64 = 6000
    }

    struct BadArgument: Error, Equatable { let message: String }

    /// `nil` when the usage was asked for.
    static func parse(_ arguments: [String]) throws -> Options? {
        var options = Options()
        var rest = arguments[...]
        while let name = rest.popFirst() {
            func value() throws -> String {
                guard let value = rest.popFirst() else { throw BadArgument(message: "\(name) needs a value") }
                return value
            }
            switch name {
            case "--help", "-h": return nil
            case "--yes": options.confirms = true
            case "--hub": options.hub = try value()
            case "--scene":
                let text = try value()
                guard let scene = FakeScene(rawValue: text) else { throw BadArgument(message: "no scene '\(text)'") }
                options.scene = scene
            case "--port":
                let text = try value()
                guard let port = UInt16(text) else { throw BadArgument(message: "'\(text)' is not a port") }
                options.port = port
            case "--hold-ms":
                let text = try value()
                guard let ms = Int64(text), ms == 0 || ApprovalRequest.holdRange.contains(ms) else {
                    throw BadArgument(message: "'\(text)' is not 0 or 1000 to 30000")
                }
                options.holdMs = ms
            case "--tiers":
                let text = try value()
                options.tiers = text.split(separator: ",").map { Tier(rawValue: String($0)) }
                guard !options.tiers.isEmpty, options.tiers.allSatisfy({ $0 == .word || $0 == .strong }) else {
                    throw BadArgument(message: "tiers are word and strong, not '\(text)'")
                }
            default: throw BadArgument(message: "unknown option \(name)")
            }
        }
        return options
    }

    /// Runs until `quit` or a signal. Returns the exit status.
    public static func run(_ arguments: [String]) async -> Int32 {
        do {
            guard let options = try parse(arguments) else {
                say(usage)
                return 0
            }
            let hub = FakeHub(scene: options.scene, now: UnixMs(Date()), holdMs: options.holdMs)
            let session = Session(hub: hub, options: options)
            await hub.onNotice { notice in Task { await session.show(notice) } }
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask {
                    try await FakeHubs.serve(hub, port: options.port) { port in await session.start(port: port) }
                }
                group.addTask {
                    for try await line in FileHandle.standardInput.bytes.lines {
                        if await !session.obey(line) { return }
                    }
                    // Standard input ended: serve on, as a background job.
                    while !Task.isCancelled { try await Task.sleep(for: .seconds(3600)) }
                }
                try await group.next()
                group.cancelAll()
            }
            return 0
        } catch let error as BadArgument {
            FileHandle.standardError.write(Data("fake-hub: \(error.message)\n\n\(usage)".utf8))
            return 2
        } catch {
            FileHandle.standardError.write(Data("fake-hub: \(error)\n".utf8))
            return 1
        }
    }

    static func say(_ text: String) {
        // Not `print`: its buffer holds the link back when the output is a pipe.
        FileHandle.standardOutput.write(Data((text + "\n").utf8))
    }

    actor Session {
        private let hub: FakeHub
        private let options: Options
        private let say: @Sendable (String) -> Void
        private var address = ""
        private var waiting: [String] = []

        init(hub: FakeHub, options: Options, say: @escaping @Sendable (String) -> Void = FakeHubCommand.say) {
            self.hub = hub
            self.options = options
            self.say = say
        }

        func start(port: UInt16) async {
            let local = "http://127.0.0.1:\(port)"
            address = options.hub ?? local
            say("fake hub on \(local), scene \(options.scene.rawValue)")
            await offer()
            say(FakeHubCommand.help)
        }

        private func offer() async {
            say("pairing link, good for one device and 10 minutes:\n\(await hub.openPairing(hub: address).link)")
        }

        func show(_ notice: FakeHub.Notice) async {
            say(notice.text)
            guard let id = notice.claimed else { return }
            waiting.append(id)
            if let words = await hub.claimedWords(id) {
                say("the device should show: \(words.joined(separator: " "))")
            }
            if options.confirms { await answer(true) } else { say("add this device? yes or no") }
        }

        private func answer(_ yes: Bool) async {
            guard let id = waiting.popLast() else { return say("no device is waiting") }
            do {
                if yes {
                    try await hub.confirmPairing(id, tiers: options.tiers)
                } else {
                    try await hub.rejectPairing(id)
                }
                say(yes ? "added" : "refused")
            } catch { say("\(error)") }
        }

        private static func words(_ signed: [SignedObject], _ field: String) -> String {
            signed.compactMap { one -> String? in
                guard let body = one.body, let fields = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
                else { return nil }
                return fields[field] as? String
            }.joined(separator: " ")
        }

        /// `false` for `quit`.
        func obey(_ line: String) async -> Bool {
            let words = line.split(separator: " ").map(String.init)
            switch words.first {
            case nil: break
            case "quit": return false
            case "help": say(FakeHubCommand.help)
            case "yes": await answer(true)
            case "no": await answer(false)
            case "pair": await offer()
            case "remove":
                for device in await hub.devices where device.onRoster && device.entry.id != hub.studioID {
                    try? await hub.removeDevice(device.entry.id)
                    say("removed \(device.entry.name)")
                }
            case "decisions":
                say("decisions: \(Self.words(await hub.receivedDecisions, "decision"))")
            case "commands":
                say("commands: \(Self.words(await hub.receivedCommands, "command"))")
            case "request":
                guard words.count == 2, let sample = SampleRequest(rawValue: words[1]) else {
                    say("requests: \(SampleRequest.allCases.map(\.rawValue).joined(separator: ", "))")
                    break
                }
                if let row = try? await hub.addRequest(sample.request(now: hub.now, holdMs: hub.holdMs)) {
                    say("\(row.id): \(row.title)")
                }
            case "orchestrator":
                guard words.count == 2 else {
                    say("which request? orchestrator <id>")
                    break
                }
                do {
                    try await hub.orchestratorDecides(words[1], .approve, reason: FakeHub.orchestratorsReason)
                    say("the orchestrator approved \(words[1])")
                } catch { say("\(error)") }
            case let word?:
                guard words.count == 1, let scene = FakeScene(rawValue: word) else {
                    say("'\(line)'? Type help. Scenes: \(FakeScene.allCases.map(\.rawValue).joined(separator: ", "))")
                    break
                }
                await hub.enter(scene)
                say("scene \(scene.rawValue)")
            }
            return true
        }
    }
}

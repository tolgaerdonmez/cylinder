// Adding and removing approver devices on the Mac by running `cy` (contract 5.3). The owner's key and
// its prompt belong to `cy`; the app only shows what it prints.
import ApprovalProtocol
import Foundation
import Observation

enum DeviceAdminsImplementation {
    @MainActor
    static func live() -> (any DeviceAdminProviding)? {
        #if os(macOS)
        CyDeviceCommand()
        #else
        nil
        #endif
    }
}

extension DeviceAdmins {
    /// Whether `cy` gets installed at this path. A screen names any other.
    public static func isUsualPlace(_ cyPath: String) -> Bool {
        #if os(macOS)
        CyDeviceCommand.knownPlaces.contains(cyPath)
        #else
        false
        #endif
    }
}

/// One line that `cy device … --json` prints.
struct CyStep: Decodable {
    let step: String
    let link: String?
    let expiresAt: UnixMs?
    let deviceId: String?
    let name: String?
    let platform: DevicePlatform?
    let presence: DevicePresence?
    let words: [String]?
    let replaces: String?
    let reason: String?
}

#if os(macOS)
@MainActor
@Observable
final class CyDeviceCommand: DeviceAdminProviding {
    private(set) var phase: DeviceAdminPhase = .idle
    private(set) var cyPath: String?

    @ObservationIgnored private let places: [String]
    @ObservationIgnored private var running: CyProcess?
    @ObservationIgnored private var isCancelled = false

    /// Where `cy` gets installed. Never the `PATH` of whoever started the app, and first the places
    /// that need an administrator to change.
    nonisolated static var knownPlaces: [String] {
        let home = NSHomeDirectory()
        return [
            "/run/current-system/sw/bin/cy", "/etc/profiles/per-user/\(NSUserName())/bin/cy",
            "/nix/var/nix/profiles/default/bin/cy", "/opt/homebrew/bin/cy", "/usr/local/bin/cy",
            "\(home)/.nix-profile/bin/cy", "\(home)/.cargo/bin/cy", "\(home)/.local/bin/cy",
        ]
    }

    init(places: [String] = CyDeviceCommand.knownPlaces) {
        self.places = places
        cyPath = places.first(where: FileManager.default.isExecutableFile)
    }

    private var isBusy: Bool { running != nil }

    func addDevice() async {
        guard !isBusy else { return }
        phase = .starting
        await run(["device", "pair", "--json"], command: "cy device pair") { [self] step in
            switch step.step {
            case "offer":
                guard let link = step.link, (try? PairingOffer.parse(link)) != nil, let end = step.expiresAt else {
                    return false
                }
                phase = .offer(link: link, expiresAt: end.date)
            case "claimed":
                guard let name = step.name, let platform = step.platform, let presence = step.presence,
                    // None from a `cy` that asks with several sets, the right ones from an older one.
                    // They are dropped: the owner compares with the device and not with this Mac.
                    let words = step.words, words.isEmpty || words.count == 6
                else { return false }
                phase = .claimed(
                    name: PlainLine.clean(name), platform: platform, presence: presence,
                    replaces: step.replaces)
            case "confirmed":
                guard let id = step.deviceId else { return false }
                phase = .confirmed(deviceID: id)
            case "rejected": phase = .rejected(reason: PlainLine.clean(step.reason ?? "declined"))
            case "expired": phase = .expired
            default: break
            }
            return true
        }
    }

    func removeDevice(named name: String) async {
        guard !isBusy else { return }
        phase = .removing(name: name)
        // `--`: a name is never read as an option.
        await run(
            ["device", "remove", "--json", "--", name], command: "cy device remove \(Session.shellWord(name))"
        ) { [self] step in
            switch step.step {
            case "removed": phase = .removed(name: name)
            case "rejected": phase = .rejected(reason: PlainLine.clean(step.reason ?? "declined"))
            default: break
            }
            return true
        }
    }

    /// `cy` ends an offer, and drops a claim, when its standard input closes.
    func cancel() async {
        guard let running else { return }
        isCancelled = true
        running.closeInput()
        Task {
            try? await Task.sleep(for: .seconds(5))
            running.terminate()
        }
        await running.ended()
    }

    func reset() { if !isBusy { phase = .idle } }

    private var isOver: Bool {
        switch phase {
        case .confirmed, .removed, .rejected, .expired, .failed, .unavailable: true
        default: false
        }
    }

    /// Runs `cy` and hands each line to `take`, which returns `false` for one it cannot use.
    private func run(_ arguments: [String], command: String, _ take: (CyStep) -> Bool) async {
        cyPath = places.first(where: FileManager.default.isExecutableFile)
        guard let cyPath else {
            phase = .unavailable(command: command)
            return
        }
        let process: CyProcess
        do { process = try CyProcess(cyPath, arguments) } catch {
            phase = .unavailable(command: command)
            return
        }
        running = process
        isCancelled = false
        for await line in process.lines where !isOver {
            guard let step = try? ContractJSON.decoder().decode(CyStep.self, from: line), take(step) else {
                phase = .failed("cy printed something this app does not know. Update the app or cy.")
                process.closeInput()
                process.terminate()
                break
            }
        }
        let status = await process.ended()
        running = nil
        guard !isOver else { return }
        if isCancelled {
            phase = .idle
        } else {
            let said = PlainLine.clean(process.errorText)
            phase = .failed(said.isEmpty ? "cy ended with status \(status)." : String(said.prefix(300)))
        }
    }
}

/// A child process that prints lines.
final class CyProcess: Sendable {
    let lines: AsyncStream<Data>
    private let process: Process
    private let input = Pipe()
    private let errors = Collected()
    private let end: Task<Int32, Never>

    /// The last part of what a child wrote.
    private final class Collected: @unchecked Sendable {
        private let lock = NSLock()
        private var data = Data()
        private var isOver = false
        func append(_ more: Data) { lock.withLock { data = (data + more).suffix(4096) } }
        func finish() { lock.withLock { isOver = true } }
        var text: String { lock.withLock { String(decoding: data, as: UTF8.self) } }
        var isComplete: Bool { lock.withLock { isOver } }
    }

    init(_ path: String, _ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(filePath: path)
        process.arguments = arguments
        // Only what `cy` needs, not whatever the app was started with.
        let given = ProcessInfo.processInfo.environment
        process.environment = given.filter { ["HOME", "USER", "LOGNAME", "TMPDIR", "LANG"].contains($0.key) }
            .merging(["PATH": "/run/current-system/sw/bin:/usr/bin:/bin:/usr/sbin:/sbin"]) { $1 }
        process.standardInput = input
        let (output, problems) = (Pipe(), Pipe())
        process.standardOutput = output
        process.standardError = problems

        let (codes, code) = AsyncStream<Int32>.makeStream()
        process.terminationHandler = {
            code.yield($0.terminationStatus)
            code.finish()
        }
        try process.run()
        self.process = process
        let errors = errors
        Thread.detachNewThread {
            while case let some = problems.fileHandleForReading.availableData, !some.isEmpty { errors.append(some) }
            errors.finish()
        }
        end = Task {
            var last: Int32 = -1
            for await status in codes { last = status }
            // A program that `cy` left behind may hold the pipe open. Nobody waits for that one.
            for _ in 0..<50 where !errors.isComplete { try? await Task.sleep(for: .milliseconds(10)) }
            return last
        }
        lines = AsyncStream { continuation in
            Thread.detachNewThread {
                var rest = Data()
                let handle = output.fileHandleForReading
                // `availableData` gives what is there at once, so a line does not wait for the next.
                while case let some = handle.availableData, !some.isEmpty, rest.count < 1 << 20 {
                    rest.append(some)
                    while let newline = rest.firstIndex(of: 0x0A) {
                        let line = rest[rest.startIndex..<newline]
                        if !line.isEmpty { continuation.yield(Data(line)) }
                        rest = Data(rest[rest.index(after: newline)...])
                    }
                }
                if !rest.isEmpty { continuation.yield(rest) }
                continuation.finish()
            }
        }
    }

    var errorText: String { errors.text }
    func closeInput() { try? input.fileHandleForWriting.close() }
    func terminate() { if process.isRunning { process.terminate() } }
    @discardableResult func ended() async -> Int32 { await end.value }
}
#endif

#if os(macOS)
import ApprovalProtocol
import Foundation
import Testing

@testable import ApproverCore

/// `cy` is a shell script here. The real one is never looked for.
extension CoreTests {
    @MainActor
    @Suite struct CyDeviceCommandTests {
        private static let link =
            "cylinder-approver://pair?v=1&id=pr_4b6n5h2k9q0v&secret=\(String(repeating: "A", count: 43))"
            + "&owner=9b1d44c07a2e51f3&exp=1797176000000&hub=https%3A%2F%2Fmac.example-tailnet.ts.net"
        private static let offer =
            #"echo '{"step":"offer","id":"pr_4b6n5h2k9q0v","link":"\#(link)","expires_at":1797176000000}'"#
        private static let claimed =
            #"echo '{"step":"claimed","device_id":"dv_1","name":"phone","platform":"ios","presence":"biometry","words":[],"replaces":null}'"#

        private func cy(_ script: String) throws -> CyDeviceCommand {
            let folder = FileManager.default.temporaryDirectory.appending(path: "cy-\(UUID().uuidString)")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let file = folder.appending(path: "cy")
            try Data("#!/bin/sh\n\(script)\n".utf8).write(to: file)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path())
            return CyDeviceCommand(places: ["/nonexistent/cy", file.path()])
        }

        @Test func pairAPhone() async throws {
            // Goes on when a file appears: the owner answers in the prompt of `cy`.
            let sign = FileManager.default.temporaryDirectory.appending(path: "cy-sign-\(UUID().uuidString)").path()
            let admin = try cy(
                """
                [ "$*" = "device pair --json" ] || exit 9
                \(Self.offer)
                \(Self.claimed)
                while [ ! -e '\(sign)' ]; do sleep 0.02; done
                echo '{"step":"confirmed","device_id":"dv_1","roster_version":8}'
                """)
            #expect(admin.phase == .idle && admin.cyPath?.hasSuffix("/cy") == true)
            let adding = Task { await admin.addDevice() }
            await until("the phone claimed") {
                admin.phase
                    == .claimed(
                        name: "phone", platform: .ios, presence: .biometry, replaces: nil)
            }
            // One at a time.
            await admin.removeDevice(named: "phone")
            try Data().write(to: URL(filePath: sign))
            await adding.value
            #expect(admin.phase == .confirmed(deviceID: "dv_1"))
            admin.reset()
            #expect(admin.phase == .idle)
        }

        /// A `cy` from before the comparison with several sets sends the right words. The Mac takes the line
        /// and does not have them.
        @Test func wordsAreNeverKept() async throws {
            for (words, isTaken) in [
                ("[]", true), (#"["orbit","maple","canyon","velvet","harbor","lunar"]"#, true),
                (#"["orbit"]"#, false), ("null", false),
            ] {
                let claimed = Self.claimed.replacingOccurrences(of: "[]", with: words)
                let admin = try cy("\(Self.offer)\n\(claimed)\ncat > /dev/null")
                let adding = Task { await admin.addDevice() }
                await until("cy said it: \(words)") {
                    switch admin.phase {
                    case .claimed, .failed: true
                    default: false
                    }
                }
                #expect(!"\(admin.phase)".contains("orbit"))
                if isTaken {
                    #expect(admin.phase == .claimed(name: "phone", platform: .ios, presence: .biometry, replaces: nil))
                    await admin.cancel()
                } else {
                    #expect(admin.phase == .failed("cy printed something this app does not know. Update the app or cy."))
                }
                await adding.value
            }
        }

        @Test func cancelClosesTheInput() async throws {
            let admin = try cy("\(Self.offer)\ncat > /dev/null")
            let adding = Task { await admin.addDevice() }
            await until("the offer is open") { if case .offer(Self.link, _) = admin.phase { true } else { false } }
            await admin.cancel()
            await adding.value
            #expect(admin.phase == .idle)
        }

        @Test func otherEnds() async throws {
            for (script, phase) in [
                (#"echo '{"step":"rejected","reason":"declined"}'"#, DeviceAdminPhase.rejected(reason: "declined")),
                (#"echo '{"step":"expired"}'"#, .expired),
                ("echo 'no owner key' >&2; exit 3", .failed("no owner key")),
                ("exit 3", .failed("cy ended with status 3.")),
                (
                    "echo hello; sleep 30",
                    .failed("cy printed something this app does not know. Update the app or cy.")
                ),
            ] {
                let admin = try cy(script)
                await admin.addDevice()
                #expect(admin.phase == phase, "\(script)")
            }
        }

        @Test func removeADevice() async throws {
            // The name is one argument, whatever is in it.
            let admin = try cy(
                """
                [ "$#$1$2$3$4$5" = "5deviceremove--json--it's; --all" ] || exit 9
                echo '{"step":"removed","device_id":"dv_1","roster_version":9}'
                """)
            await admin.removeDevice(named: "it's; --all")
            #expect(admin.phase == .removed(name: "it's; --all"))
        }

        @Test func cyNotFound() async throws {
            let admin = CyDeviceCommand(places: ["/nonexistent/cy"])
            #expect(admin.cyPath == nil)
            await admin.addDevice()
            #expect(admin.phase == .unavailable(command: "cy device pair"))
            await admin.removeDevice(named: "old phone")
            #expect(admin.phase == .unavailable(command: "cy device remove 'old phone'"))
        }
    }
}
#endif

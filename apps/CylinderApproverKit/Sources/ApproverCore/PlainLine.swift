// The contract's text rule (section 3) for what the owner types, and the cleaning of what a hub
// reports. Signed bodies are checked by ApprovalProtocol.
import ApprovalProtocol
import Foundation

enum PlainLine {
    /// One line that reads in the order it is written, of at most `limit` Unicode scalars.
    static func isAllowed(_ text: String, atMost limit: Int) -> Bool {
        text.unicodeScalars.count <= limit && !text.unicodeScalars.contains(where: breaksRule)
    }

    static func breaksRule(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x2028, 0x2029, 0x061C, 0x200E, 0x200F, 0x202A...0x202E, 0x2066...0x2069: true
        default: scalar.properties.generalCategory == .control
        }
    }

    /// Nobody signed the hub's lists, so any text of theirs may hold characters that reorder a line.
    static func clean(_ reported: String) -> String { AgentText(reported).description }
}

enum DeviceNameImplementation {
    static func isAllowed(_ name: String) -> Bool {
        PlainLine.isAllowed(name, atMost: PairingClaim.longestName) && !PlainLine.clean(name).isEmpty
    }

    static func suggestion(from name: String) -> String {
        var clean = PlainLine.clean(name)
        while clean.unicodeScalars.count > PairingClaim.longestName { clean.removeLast() }
        clean = clean.trimmingCharacters(in: .whitespaces)
        return isAllowed(clean) ? clean : DevicePlatform.current == .macos ? "mac" : "phone"
    }
}

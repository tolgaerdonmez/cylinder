// What this device asks for before it signs.
import LocalAuthentication

enum PresenceSymbol {
    /// The symbol, and what it is called.
    static var name: String { found.symbol }
    static var word: String { found.word }

    private static let found: (symbol: String, word: String) = {
        #if os(macOS)
        return ("touchid", "Touch ID")
        #else
        let context = LAContext()
        // Shows nothing. The type is known only after this call, also when it says no.
        _ = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        return switch context.biometryType {
        case .touchID: ("touchid", "Touch ID")
        case .none: ("lock.open", "the passcode")
        default: ("faceid", "Face ID")
        }
        #endif
    }()
}

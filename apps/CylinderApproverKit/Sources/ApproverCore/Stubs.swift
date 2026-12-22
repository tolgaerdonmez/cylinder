// Placeholder behind API.swift. Step 6 (ApproverCore) replaces it with the real session in its own
// files and deletes this file. `Fixtures.swift` and `FixtureSession.swift` stay: previews and UI
// tests use them.

enum SessionsImplementation {
    @MainActor
    static func live(_ configuration: SessionConfiguration) -> any SessionProviding {
        fatalError("not built yet: the session (step 6)")
    }
}

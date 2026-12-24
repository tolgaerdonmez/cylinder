import Testing

@testable import FakeHub

@Suite struct InterfaceTests {
    @Test func sceneNamesAreCommandLineWords() {
        #expect(FakeScene.allCases.count == 18)
        #expect(FakeScene(rawValue: "submitted-then-refused") == .submittedThenRefused)
        for scene in FakeScene.allCases {
            #expect(scene.rawValue.allSatisfy { $0.isLowercase || $0 == "-" })
        }
    }
}

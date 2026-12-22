import Testing

@testable import FakeHub

@Suite struct InterfaceTests {
    @Test func sceneNamesAreCommandLineWords() {
        #expect(FakeScene.allCases.count == 17)
        #expect(FakeScene(rawValue: "submitted-then-refused") == .submittedThenRefused)
        for scene in FakeScene.allCases {
            #expect(scene.rawValue.allSatisfy { $0.isLowercase || $0 == "-" })
        }
    }
}

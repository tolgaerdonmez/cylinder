// Real touches on the app, against the fake hub that scripts/ios-touch.sh starts. The keys are software, and
// a dialog plays Face ID. Not part of test.sh: it needs a booted simulator.
import XCTest

@MainActor
final class TouchTests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws { continueAfterFailure = false }

    // MARK: Steps

    /// The hub in `scene`, and the app paired with it. `requests`: more that arrive, in this order.
    private func start(_ scene: String, _ requests: [String] = [], _ options: [String] = []) throws {
        let hub = try Hub()
        try hub.tell("remove", expecting: nil)
        try hub.tell(scene, expecting: "scene \(scene)")
        for request in requests { _ = try hub.request(request) }
        app = XCUIApplication()
        app.launchArguments = ["-faceid", "YES", "-pair", try hub.link()] + options
        app.launch()
        // The question about notifications comes once per install.
        let question = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        if question.waitForExistence(timeout: 3) { question.buttons.element(boundBy: 1).tap() }
    }

    private func waits(_ count: Int, _ line: UInt = #line) {
        XCTAssert(app.navigationBars["\(count) waiting"].waitForExistence(timeout: 10), "\(count) waiting", line: line)
    }

    private func isEmpty(_ line: UInt = #line) {
        XCTAssert(app.staticTexts["Nothing is waiting"].waitForExistence(timeout: 10), "nothing is waiting", line: line)
    }

    /// From one place to another in shares of the screen, with a stop at the end or without.
    private func move(
        _ from: (Double, Double), _ to: (Double, Double), hold: Double = 0.05, speed: XCUIGestureVelocity = 700
    ) {
        app.coordinate(withNormalizedOffset: CGVector(dx: from.0, dy: from.1)).press(
            forDuration: 0.01, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: to.0, dy: to.1)),
            withVelocity: speed, thenHoldForDuration: hold)
    }
    private func swipeRight(hold: Double = 0.05) { move((0.12, 0.55), (0.85, 0.55), hold: hold) }
    private func swipeLeft() { move((0.85, 0.55), (0.2, 0.55)) }

    private func ticks(_ value: String) -> XCUIElementQuery {
        app.switches.matching(NSPredicate(format: "value == %@", value))
    }

    private func label(_ text: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }
    private func has(_ text: String, _ line: UInt = #line) {
        XCTAssert(label(text).waitForExistence(timeout: 10), text, line: line)
    }
    /// On the top card. XCTest also finds parts of the cards behind, which VoiceOver does not
    /// (`DeckRenderTests.onlyTheTopCardIsRead`), so this asks what a finger would hit.
    private func isOnTop(_ text: String, _ line: UInt = #line) {
        let hit = expectation(for: NSPredicate(format: "isHittable == YES"), evaluatedWith: label(text))
        XCTAssertEqual(XCTWaiter.wait(for: [hit], timeout: 12), .completed, "\(text) is on top", line: line)
    }

    private func face(_ answer: String, _ line: UInt = #line) {
        let button = app.alerts["Pretend Face ID"].buttons[answer]
        XCTAssert(button.waitForExistence(timeout: 10), "Face ID is asked for", line: line)
        button.tap()
    }

    /// The first second of a card, in which nothing is approved.
    private func read() { Thread.sleep(forTimeInterval: 1.6) }

    /// For the pictures of the report: only where the script names a folder.
    private func picture(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["PICTURES"], !folder.isEmpty else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }

    // MARK: In part

    /// Two of three things: said before, refused in the result and in the list of who has access.
    func testAllowingAPart() throws {
        try start("in-part")
        waits(3)
        read()
        picture("1-strong")
        // Nothing is ticked, so nothing goes to the right.
        swipeRight()
        waits(3)
        // One of the requests takes all or nothing: a single tick is not enough there.
        has("It is all or nothing")
        ticks("not ticked").firstMatch.tap()
        XCTAssert(app.buttons["One more tick"].waitForExistence(timeout: 5))
        swipeRight()
        waits(3)
        app.buttons["Later"].tap()
        read()
        // Only what is automatic is ticked, which is no choice yet.
        XCTAssertEqual(ticks("ticked").count, 1)
        XCTAssert(app.buttons["Tick first"].exists)
        ticks("not ticked").firstMatch.tap()
        XCTAssert(app.buttons["Allow 2 of 3"].waitForExistence(timeout: 5))
        has("Will be refused.")
        picture("2-in-part")
        swipeRight()
        face("Look")
        waits(2)
        has("Allowed 2, refused 1")
        picture("3-allowed")
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'access now'")).firstMatch.tap()
        has("Refused: ")
        picture("4-access")
    }

    func testAHarmlessOneStartsTicked() throws {
        try start("quiet", ["partial-read"])
        waits(1)
        read()
        let all = ticks("ticked").count
        XCTAssertGreaterThan(all, 1)
        XCTAssert(app.buttons["Approve"].exists)
        ticks("ticked").firstMatch.tap()
        XCTAssert(app.buttons["Allow \(all - 1) of \(all)"].waitForExistence(timeout: 5))
        for _ in 1..<all { ticks("ticked").firstMatch.tap() }
        // Nothing left to allow: only a no.
        XCTAssert(app.buttons["Tick first"].waitForExistence(timeout: 5))
        swipeRight()
        waits(1)
    }

    // MARK: Swiping

    func testScrollingAndShortSwipesAnswerNothing() throws {
        try start("two-pending")
        waits(2)
        read()
        // Up and down scrolls, also when it is a little to the side.
        move((0.5, 0.7), (0.62, 0.3))
        waits(2)
        move((0.5, 0.35), (0.42, 0.7))
        // Too short: it comes back.
        move((0.8, 0.55), (0.62, 0.55))
        move((0.2, 0.55), (0.45, 0.55))
        waits(2)
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    func testADenialAndItsUndo() throws {
        try start("two-pending")
        waits(2)
        swipeLeft()
        waits(1)
        picture("5-denied")
        try XCTAssertEqual(Hub().denials(), 1, "it went out at once")
        app.buttons["Undo"].tap()
        waits(2)
        // Longer than its box would have held it: it is still there.
        Thread.sleep(forTimeInterval: 7)
        waits(2)
        app.buttons["Deny"].tap()
        waits(1)
        // The bar goes by itself, and with it everything that could be pressed there.
        XCTAssert(app.buttons["Undo"].waitForNonExistence(timeout: 10))
        waits(1)
        try XCTAssertEqual(Hub().denials(), 2)
    }

    /// Taking a yes back asks for no Face ID, and "End it" comes only after the ring.
    func testAYesAndItsUndo() throws {
        try start("quiet", ["docs-typo", "read-pulls"])
        waits(2)
        read()
        swipeRight()
        face("Look")
        waits(1)
        has("Allowed")
        XCTAssertFalse(app.buttons["End it"].exists)
        picture("5-allowed")
        app.buttons["Undo"].tap()
        waits(2)
        XCTAssertFalse(app.alerts.firstMatch.exists)
        isOnTop("Change code in acme/docs")
        read()
        app.buttons["Hold to approve"].press(forDuration: 1.1)
        waits(1)
        XCTAssert(app.buttons["Undo"].waitForExistence(timeout: 5))
        XCTAssert(app.buttons["End it"].waitForExistence(timeout: 12))
        XCTAssertFalse(app.buttons["Undo"].exists)
    }

    func testUndoThatIsTooLate() throws {
        try start("undo-too-late")
        waits(2)
        swipeLeft()
        waits(1)
        app.buttons["Undo"].tap()
        has("Too late. Already denied.")
        picture("5-too-late")
        waits(1)
        XCTAssertFalse(app.buttons["Undo"].exists)
    }

    /// Leaving sends nothing and changes nothing: the denial was out before.
    func testLeavingChangesNothing() throws {
        try start("two-pending")
        waits(2)
        swipeLeft()
        waits(1)
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 7)
        try XCTAssertEqual(Hub().denials(), 1)
        app.activate()
        waits(1)
        try XCTAssertEqual(Hub().denials(), 1)
    }

    // MARK: Face ID

    /// A cancelled Face ID brings the card back. After one that worked a tap and a flick approve nothing.
    func testWithoutAFaceAYesTakesLonger() throws {
        try start("quiet", ["docs-typo", "read-pulls", "issue-triage"])
        waits(3)
        read()
        swipeRight()
        face("Cancel")
        has("Not approved. You stopped it.")
        waits(3)
        read()
        app.buttons["Approve"].tap()
        face("Look")
        waits(2)
        read()
        picture("6-no-face-id")
        app.buttons["Hold to approve"].tap()
        move((0.1, 0.55), (0.95, 0.55), hold: 0, speed: .fast)
        read()
        waits(2)
        app.buttons["Hold to approve"].press(forDuration: 1.1)
        waits(1)
        read()
        swipeRight(hold: 0.9)
        isEmpty()
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    /// He ends the five minutes himself, and the next yes asks again.
    func testEndingTheFiveMinutes() throws {
        try start("quiet", ["docs-typo", "read-pulls"])
        waits(2)
        read()
        app.buttons["Approve"].tap()
        face("Look")
        waits(1)
        read()
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'No Face ID'")).firstMatch.tap()
        app.buttons["Ask for Face ID again"].tap()
        XCTAssert(app.buttons["Approve"].waitForExistence(timeout: 5))
        app.buttons["Approve"].tap()
        face("Look")
        isEmpty()
    }

    // MARK: Misleading, and over

    /// Each of the misleading requests: a yes needs a tick, or there is none.
    func testMisleadingRequests() throws {
        try start("hostile")
        XCTAssert(app.navigationBars.matching(NSPredicate(format: "identifier CONTAINS 'waiting'")).firstMatch.waitForExistence(timeout: 10))
        let title = app.navigationBars.firstMatch.identifier
        let count = try XCTUnwrap(Int(title.prefix { $0.isNumber }))
        for number in 1...count {
            read()
            picture("h\(number)")
            if !app.buttons["Approve"].exists {
                swipeRight()
                XCTAssertFalse(app.alerts.firstMatch.waitForExistence(timeout: 0.5))
            }
            if number < count { app.buttons["Later"].tap() }
        }
        waits(count)
    }

    /// A new request goes behind the card he reads, also a strong one. When somebody else answers the one he
    /// reads, it says who, and goes by itself.
    func testDecidedByTheOrchestratorWhileOnTop() throws {
        try start("quiet")
        isEmpty()
        let hub = try Hub()
        let id = try hub.request("read-pulls")
        waits(1)
        _ = try hub.request("restart-service")
        waits(2)
        isOnTop("Read pull requests in acme/site")
        try hub.tell("orchestrator \(id)", expecting: "the orchestrator approved")
        has("Your orchestrator approved this")
        has("Read pull requests in acme/site")
        waits(1)
        picture("7-orchestrator")
        // Nobody touches it: after some seconds it goes by itself.
        XCTAssertFalse(label("Strong request").isHittable)
        isOnTop("Strong request")
        waits(1)
    }

    /// What a notification and the widget open, while the app is on another page: the right card comes to the
    /// top, and nothing is answered.
    func testALinkOpensItsCard() throws {
        try start("quiet")
        isEmpty()
        let hub = try Hub()
        _ = try hub.request("docs-typo")
        waits(1)
        let id = try hub.request("read-pulls")
        waits(2)
        isOnTop("Change code in acme/docs")
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'access now'")).firstMatch.tap()
        XCTAssert(app.navigationBars["Access now"].waitForExistence(timeout: 5))
        XCUIDevice.shared.system.open(try XCTUnwrap(URL(string: "cylinder-approver://request/\(id)")))
        // iOS asks when it was not the app itself.
        let question = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        if question.waitForExistence(timeout: 3) { question.buttons.element(boundBy: 1).tap() }
        isOnTop("Read pull requests in acme/site")
        XCTAssertFalse(app.navigationBars["Access now"].exists)
        waits(2)
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    // MARK: Push

    /// As the hub sends it, and without Apple. The extension has no keys in a simulator, so the text of the push
    /// stays, and the tap still finds the request. A simulator takes no silent push.
    func testAPushOpensItsCard() throws {
        try start("quiet")
        isEmpty()
        let hub = try Hub()
        _ = try hub.request("docs-typo")
        waits(1)
        let id = try hub.request("read-pulls")
        waits(2)
        isOnTop("Change code in acme/docs")
        XCUIDevice.shared.press(.home)

        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let banner = springboard.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS 'A request is waiting'")).firstMatch
        /// A finger that is there before the banner has come to rest opens nothing.
        func tapBanner(_ why: String) {
            XCTAssert(banner.waitForExistence(timeout: 15), why)
            Thread.sleep(forTimeInterval: 1)
            picture("push")
            banner.tap()
        }
        try hub.push(id)
        tapBanner("a banner with the text of the push")
        isOnTop("Read pull requests in acme/site")
        waits(2)

        // On the deck the same push says nothing new.
        try hub.push(id)
        XCTAssertFalse(banner.waitForExistence(timeout: 4), "no banner over the deck")

        // On another page it does.
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'access now'")).firstMatch.tap()
        XCTAssert(app.navigationBars["Access now"].waitForExistence(timeout: 5))
        try hub.push(id)
        tapBanner("a banner over another page")
        isOnTop("Read pull requests in acme/site")
    }

    // MARK: Pages

    func testEndingAccessTakesTwoTaps() throws {
        try start("quiet")
        isEmpty()
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'access now'")).firstMatch.tap()
        let end = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'End ' AND label CONTAINS '“ci-cache”'")).firstMatch
        XCTAssert(end.waitForExistence(timeout: 10))
        end.doubleTap()
        // A double tap asked, and ended nothing.
        let again = app.buttons["End it now, once more"]
        XCTAssert(again.waitForExistence(timeout: 3))
        Thread.sleep(forTimeInterval: 0.6)
        again.tap()
        XCTAssert(
            app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'End'")).firstMatch.waitForExistence(timeout: 10))
        picture("8-ended")
    }

    func testTheOtherPages() throws {
        try start("busy-day")
        XCTAssert(app.navigationBars.matching(NSPredicate(format: "identifier CONTAINS 'waiting'")).firstMatch.waitForExistence(timeout: 10))
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'access now'")).firstMatch.tap()
        for (row, title) in [("Automatic", "Automatic"), ("Earlier", "Earlier"), ("Activity", "Activity"), ("Machines", "Machines"), ("Settings", "Settings")] {
            let link = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", row)).firstMatch
            while !link.isHittable { app.swipeUp() }
            link.tap()
            XCTAssert(app.navigationBars[title].waitForExistence(timeout: 10), title)
            Thread.sleep(forTimeInterval: 0.5)
            picture("p-\(title.lowercased())")
            app.navigationBars[title].buttons.firstMatch.tap()
            XCTAssert(app.navigationBars["Access now"].waitForExistence(timeout: 5))
        }
    }
}

/// The fake hub of ios-touch.sh: a pipe with its commands, and a file with what it says.
@MainActor
private struct Hub {
    private let input: String
    private let output: String

    init() throws {
        let environment = ProcessInfo.processInfo.environment
        input = try XCTUnwrap(environment["HUB_IN"], "start this with apps/scripts/ios-touch.sh")
        output = try XCTUnwrap(environment["HUB_OUT"])
    }

    private var said: String { (try? String(contentsOfFile: output, encoding: .utf8)) ?? "" }

    /// What it says after a command, once `expecting` is in it.
    @discardableResult
    func tell(_ command: String, expecting: String?) throws -> String {
        let before = said.count
        let pipe = try XCTUnwrap(FileHandle(forWritingAtPath: input))
        try pipe.write(contentsOf: Data("\(command)\n".utf8))
        try pipe.close()
        guard let expecting else {
            Thread.sleep(forTimeInterval: 0.3)
            return ""
        }
        let end = Date.now + 10
        while .now < end {
            let new = String(said.dropFirst(before))
            if new.contains(expecting), new.hasSuffix("\n") { return new }
            Thread.sleep(forTimeInterval: 0.05)
        }
        XCTFail("the fake hub did not answer '\(command)'")
        return ""
    }

    /// The hub's push about a request.
    func push(_ id: String) throws {
        let pipe = try XCTUnwrap(ProcessInfo.processInfo.environment["PUSH_IN"].flatMap(FileHandle.init(forWritingAtPath:)))
        try pipe.write(contentsOf: Data("\(id)\n".utf8))
        try pipe.close()
    }

    /// A new request arrives. Its id.
    func request(_ name: String) throws -> String {
        let answer = try tell("request \(name)", expecting: "ar_")
        return try XCTUnwrap(answer.split(whereSeparator: { " :\n".contains($0) }).first { $0.hasPrefix("ar_") }.map(String.init))
    }

    func link() throws -> String {
        let answer = try tell("pair", expecting: "cylinder-approver://")
        return try XCTUnwrap(answer.split(separator: "\n").first { $0.hasPrefix("cylinder-approver://") }.map(String.init))
    }

    /// How many denials reached it since the scene began.
    func denials() throws -> Int {
        let answer = try tell("decisions", expecting: "decisions: ")
        let line = try XCTUnwrap(answer.split(separator: "\n").last { $0.hasPrefix("decisions: ") })
        return line.split(separator: " ").count { $0 == "deny" }
    }
}

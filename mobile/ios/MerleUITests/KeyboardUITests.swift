import XCTest

/// The keyboard never traps anyone: return and the keys above it go through the fields, and it can be put away.
@MainActor
final class KeyboardUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testTheFieldsOfASignInFollowOneAnother() {
        let app = XCUIApplication.merle()
        app.buttons["Get started"].tap()
        app.fill(app.textFields["Email address"], with: "bea@merle.invalid\n")
        let password = app.secureTextFields["App password"]
        XCTAssert(password.waitForExistence(timeout: 30))
        let (incoming, outgoing) = (app.textFields["Incoming, IMAP"], app.textFields["Outgoing, SMTP"])
        let ports = app.textFields.matching(identifier: "Port")

        password.tap()
        XCTAssertFalse(app.buttons["Previous field"].isEnabled, "nothing comes before the first")
        app.typeText("not-a-password\n")
        isTyped(in: incoming)
        app.typeText("127.0.0.1\n")
        // Digits have no return.
        isTyped(in: ports.element(boundBy: 0))
        app.buttons["Next field"].tap()
        isTyped(in: outgoing)
        app.typeText("127.0.0.1")
        app.buttons["Previous field"].tap()
        app.buttons["Previous field"].tap()
        isTyped(in: incoming)
        for _ in 0..<4 { app.buttons["Next field"].tap() }
        isTyped(in: app.textFields["Username"])
        XCTAssertFalse(app.buttons["Next field"].isEnabled, "nothing comes after the last")
        XCTAssertLessThan(app.textFields["Username"].frame.maxY, app.keyboards.firstMatch.frame.minY, "the keyboard covers it")

        // The last one's return signs in.
        app.typeText("\n")
        XCTAssert(app.text(containing: "127.0.0.1").waitForExistence(timeout: 30))
        XCTAssertEqual(incoming.value as? String, "127.0.0.1")
    }

    func testTheKeyboardMakesWayWhileWritingAndWhatIsTypedStaysInSight() {
        let app = XCUIApplication.merle(samples: 50)
        let (keyboard, message) = (app.keyboards.firstMatch, app.textViews["Message"])
        app.buttons["Compose"].tap()
        XCTAssert(message.waitForExistence(timeout: 10))
        XCTAssert(keyboard.waitForExistence(timeout: 5))
        let (middle, bottom) = (app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4)), app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.98)))
        middle.press(forDuration: 0.05, thenDragTo: bottom)
        XCTAssert(isAway(keyboard))

        message.tap()
        app.typeText((1...30).map { "Line \($0)" }.joined(separator: "\n"))
        // The page goes after the typing, which here is faster than anyone's.
        let bar = app.buttons["Attach"]
        var waits = 0
        while message.frame.maxY > bar.frame.minY, waits < 20 { (waits, _) = (waits + 1, usleep(250_000)) }
        XCTAssertLessThanOrEqual(message.frame.maxY, bar.frame.minY, "the end is under the bar")
    }

    func testTheEndOfAPastedTextIsInSight() {
        UIPasteboard.general.string = (1...30).map { "Line \($0)" }.joined(separator: "\n")
        let app = XCUIApplication.merle(samples: 50)
        let (message, paste) = (app.textViews["Message"], app.menuItems["Paste"].firstMatch)
        app.buttons["Compose"].tap()
        XCTAssert(message.waitForExistence(timeout: 10))
        message.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        message.tap()
        XCTAssert(paste.waitForExistence(timeout: 5))
        paste.tap()
        XCTAssert(app.buttons["Attach"].waitForExistence(timeout: 5))
        sleep(2)
        XCTAssertEqual((message.value as? String)?.suffix(7), "Line 30")
        XCTAssertLessThanOrEqual(message.frame.maxY, app.buttons["Attach"].frame.minY, "the cursor is under the bar")
    }

    private func isTyped(in field: XCUIElement, line: UInt = #line) {
        let isFocused = XCTNSPredicateExpectation(predicate: NSPredicate(format: "hasKeyboardFocus == true"), object: field)
        XCTAssertEqual(XCTWaiter().wait(for: [isFocused], timeout: 5), .completed, "\(field) isn't typed in", line: line)
    }

    /// Gone, or below the screen, where it stays for a while.
    private func isAway(_ keyboard: XCUIElement) -> Bool {
        let bottom = XCUIApplication().frame.maxY
        for _ in 0..<20 where keyboard.exists && keyboard.frame.minY < bottom { usleep(250_000) }
        return !keyboard.exists || keyboard.frame.minY >= bottom
    }
}

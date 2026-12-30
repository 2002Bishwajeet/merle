import XCTest

@MainActor
final class SignInUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// From the welcome to a server that isn't there: every step says what to correct and keeps what was typed.
    func testSigningInSaysWhatToCorrect() {
        let app = XCUIApplication.merle()
        app.buttons["Get started"].tap()
        let address = app.textFields["Email address"]
        app.fill(address, with: "bea")
        app.buttons["Continue"].tap()
        XCTAssert(app.staticTexts["Enter your email address, like ada@example.org."].waitForExistence(timeout: 5))

        // A domain that never exists, so nothing is found for it.
        address.typeText("@merle.invalid\n")
        XCTAssert(app.staticTexts["Servers and password"].waitForExistence(timeout: 30))
        XCTAssert(app.staticTexts["Merle found no settings for merle.invalid. Your provider's help pages list them."].exists)

        app.fill(app.secureTextFields["App password"], with: "not-a-password")
        app.fill(app.textFields["Incoming, IMAP"], with: "127.0.0.1")
        app.fill(app.textFields["Port"].firstMatch, with: "1")
        app.fill(app.textFields["Outgoing, SMTP"], with: "127.0.0.1")
        app.buttons["Sign in"].tap()
        let refusal = app.staticTexts.containing(NSPredicate(format: "label CONTAINS '127.0.0.1'")).firstMatch
        XCTAssert(refusal.waitForExistence(timeout: 30))
        XCTAssertEqual(app.textFields["Incoming, IMAP"].value as? String, "127.0.0.1")
        app.buttons["Show password"].tap()
        XCTAssertEqual(app.textFields["App password"].value as? String, "not-a-password")
    }
}

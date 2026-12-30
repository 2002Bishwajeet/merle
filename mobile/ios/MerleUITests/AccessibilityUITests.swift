import XCTest

/// Apple's own audit of the sign-in screens, the list and the reader: labels, traits and sizes to tap.
@MainActor
final class AccessibilityUITests: XCTestCase {
    func testSigningIn() throws {
        let app = XCUIApplication.merle()
        XCTAssert(app.buttons["Get started"].waitForExistence(timeout: 5))
        try audit(app)
        app.buttons["Get started"].tap()
        XCTAssert(app.textFields["Email address"].waitForExistence(timeout: 5))
        try audit(app)
        app.fill(app.textFields["Email address"], with: "bea@merle.invalid\n")
        XCTAssert(app.staticTexts["Servers and password"].waitForExistence(timeout: 30))
        try audit(app)
    }

    /// The made-up account has no password on this phone.
    func testSigningInAgain() throws {
        let app = XCUIApplication.merle(samples: 20)
        XCTAssert(app.buttons["Sign in again"].waitForExistence(timeout: 15))
        app.buttons["Sign in again"].tap()
        XCTAssert(app.secureTextFields["App password"].waitForExistence(timeout: 5))
        app.buttons["Sign in"].tap()
        XCTAssert(app.staticTexts["Enter the app password."].waitForExistence(timeout: 5))
        // The list shows through behind the sheet, where nothing can be reached.
        try audit(app, except: .elementDetection)
    }

    func testMail() throws {
        let app = XCUIApplication.merle(samples: 200)
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Inès'")).firstMatch
        XCTAssert(row.waitForExistence(timeout: 15))
        try audit(app)
        row.tap()
        XCTAssert(app.buttons["Star"].waitForExistence(timeout: 10))
        try audit(app)
    }
}

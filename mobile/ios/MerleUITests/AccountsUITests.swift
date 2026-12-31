import XCTest

/// Through mobile/fake-mail-server.py: another account, and a password it no longer takes.
@MainActor
final class AccountsUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testAnotherAccountIsAddedAndTheListSaysWhoseMailItShows() {
        let app = XCUIApplication.merle(samples: 50)
        app.addAccount("second")
        XCTAssert(app.staticTexts["Your mail is here"].waitForExistence(timeout: 30))
        app.buttons["Open inbox"].tap()
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        XCTAssert(app.text(containing: "second@merle.invalid, ").exists)
        XCTAssertFalse(app.row(from: "Inès").exists)

        app.openAccounts()
        XCTAssert(app.row(from: "second@merle.invalid").waitForExistence(timeout: 5))
        XCTAssert(app.row(from: "second@merle.invalid").isSelected && !app.row(from: "All accounts").isSelected)
        app.row(from: "All accounts").tap()
        XCTAssert(app.text(containing: "All accounts, ").waitForExistence(timeout: 5))
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 5))

        // Each account has its own mailboxes there.
        app.buttons["Mailboxes"].tap()
        XCTAssert(app.staticTexts["second@merle.invalid"].waitForExistence(timeout: 5) && app.staticTexts["bea@example.org"].exists)
        app.buttons["Close"].tap()

        app.openAccounts()
        app.choose("bea@example.org")
        XCTAssert(app.text(containing: "bea@example.org, ").waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: "Ada Lovelace").exists)
    }

    func testAnAccountIsNotAddedAfterAll() {
        let app = XCUIApplication.merle(samples: 50)
        app.openAccounts()
        app.choose("Add account")
        XCTAssert(app.textFields["Email address"].waitForExistence(timeout: 5))
        app.buttons["Close"].tap()
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 5))
    }

    func testARefusedPasswordIsUpdatedAboveTheList() {
        let app = XCUIApplication.merle()
        app.enterServers(as: "changed-\(UUID().uuidString.prefix(8).lowercased())", password: "right-password")
        XCTAssert(app.buttons["Open inbox"].waitForExistence(timeout: 30))
        app.buttons["Open inbox"].tap()
        let words = app.text(containing: "The server refused the password today. Nothing new comes in until it's updated.")
        XCTAssert(words.waitForExistence(timeout: 20))
        app.buttons["Update password"].tap()
        app.fill(app.secureTextFields["App password"], with: "right-password\n")
        XCTAssert(app.text(containing: "127.0.0.1 refused this password.").waitForExistence(timeout: 10))
        XCTAssert(app.secureTextFields["App password"].exists, "it is refused, and stays to be corrected")
        app.fill(app.secureTextFields["App password"], with: "new-password\n")
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        XCTAssert(words.waitForNonExistence(timeout: 5))
    }
}

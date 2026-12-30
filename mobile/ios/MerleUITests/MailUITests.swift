import XCTest

@MainActor
final class MailUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testAnEncryptedEmailOpensAndGoesBack() {
        let app = XCUIApplication.merle(samples: 200)
        let row = row(from: "Inès", in: app)
        XCTAssert(row.label.hasPrefix("Unread"))
        row.tap()
        XCTAssert(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'The street door code'")).firstMatch.waitForExistence(timeout: 10))
        XCTAssert(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Signed by ines@example.org'")).firstMatch.exists)
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(row.waitForExistence(timeout: 5))
        XCTAssertFalse(row.label.hasPrefix("Unread"))
    }

    func testASwipeArchivesAndUndoBringsItBack() {
        let app = XCUIApplication.merle(samples: 200)
        let row = row(from: "Marek", in: app)
        row.swipeLeft()
        app.buttons["Archive"].firstMatch.tap()
        XCTAssert(row.waitForNonExistence(timeout: 5))
        app.buttons["Undo"].tap()
        XCTAssert(row.waitForExistence(timeout: 5))
    }

    func testAnotherMailboxOpens() {
        let app = XCUIApplication.merle(samples: 200)
        _ = row(from: "Marek", in: app)
        app.buttons["Mailboxes"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Sent'")).firstMatch.tap()
        XCTAssert(app.navigationBars["Sent"].waitForExistence(timeout: 5))
    }

    private func row(from name: String, in app: XCUIApplication) -> XCUIElement {
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch
        XCTAssert(row.waitForExistence(timeout: 15), "no email from \(name)")
        return row
    }
}

import XCTest

@MainActor
final class MailUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testAnEncryptedEmailOpensAndGoesBack() {
        let app = XCUIApplication.merle(samples: 200)
        let row = row(from: "Inès", in: app)
        XCTAssert(row.label.hasPrefix("Unread"))
        row.tap()
        XCTAssert(app.text(containing: "The street door code").waitForExistence(timeout: 10))
        XCTAssert(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Signed by ines@example.org'")).firstMatch.exists)
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(row.waitForExistence(timeout: 5))
        XCTAssertFalse(row.label.hasPrefix("Unread"))
    }

    func testASwipeArchivesAndUndoBringsItBack() {
        let app = XCUIApplication.merle(samples: 200)
        let row = row(from: "Minutes from Thursday", in: app)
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

    func testASwipeFromTheSideShowsTheMailboxes() {
        let app = XCUIApplication.merle(samples: 50)
        _ = row(from: "Marek", in: app)
        let (side, middle) = (app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5)), app.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5)))
        side.press(forDuration: 0.05, thenDragTo: middle)
        XCTAssert(app.navigationBars["Mailboxes"].waitForExistence(timeout: 5))
        for mailbox in ["Inbox", "Drafts", "Sent", "Junk", "Trash"] { XCTAssert(app.row(from: mailbox).exists, mailbox) }
        app.openMailbox("Junk")
        XCTAssert(app.row(from: "Your parcel is waiting for a fee").waitForExistence(timeout: 5))
    }

    /// Again and again, as its picture once seemed dead: also after it was closed by a tap beside it, and after Settings.
    func testTheAccountPictureAlwaysOpensTheAccounts() {
        let app = XCUIApplication.merle(samples: 50)
        for _ in 0..<3 {
            app.openAccounts()
            XCTAssert(app.row(from: "Add account").waitForExistence(timeout: 5))
            XCTAssertGreaterThan(app.row(from: "Add account").frame.minX, app.frame.width * 0.1, "it is beside the picture, not over the page")
            app.closePopover()
            XCTAssert(app.row(from: "Add account").waitForNonExistence(timeout: 5))
        }
        app.openSettings()
        app.goBack()
        app.openAccounts()
        XCTAssert(app.row(from: "Add account").waitForExistence(timeout: 5))
    }

    private func row(from name: String, in app: XCUIApplication) -> XCUIElement {
        let row = app.row(from: name)
        XCTAssert(row.waitForExistence(timeout: 15), "no email from \(name)")
        return row
    }
}

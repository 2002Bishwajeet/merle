import XCTest

@MainActor
final class SendingUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// Why a message isn't encrypted, and the way to a key for the one who lacks it. The made-up keys ask nobody.
    func testWhoAMessageIsEncryptedTo() {
        let app = XCUIApplication.merle(samples: 50)
        app.compose(to: ["ines@example.org", "Paola Conti <paola@example.net>"])
        app.buttons["Not encrypted"].tap()
        XCTAssert(app.text(containing: "Paola has none that Merle knows.").waitForExistence(timeout: 5))
        XCTAssert(app.text(containing: "Has a key").exists && app.text(containing: "No key").exists)
        XCTAssert(app.staticTexts["Merle asks example.net, then keys.openpgp.org. Both see the address."].exists)
        app.buttons["Look for Paola's key"].tap()
        XCTAssert(app.text(containing: "Key not in use").waitForExistence(timeout: 10))
        app.buttons["Review key"].tap()
        XCTAssert(app.text(containing: "Is this Paola Conti's key?").waitForExistence(timeout: 5))
        app.buttons["Use without checking"].tap()
        // As on the desktop, a message that can be encrypted is, unless that is turned off.
        XCTAssert(app.navigationBars["Encrypted"].waitForExistence(timeout: 5))
        XCTAssert(app.staticTexts["Only the people it goes to can read it."].exists)
        app.switches["Encrypt"].switches.firstMatch.tap()
        XCTAssert(app.navigationBars["Not encrypted"].waitForExistence(timeout: 5))
        XCTAssert(app.staticTexts["Everyone has a key, so Merle can encrypt it."].exists)
        app.switches["Encrypt"].switches.firstMatch.tap()
        XCTAssert(app.navigationBars["Encrypted"].waitForExistence(timeout: 5))
        XCTAssert(app.buttons["Close"].firstMatch.tap(untilGone: app.navigationBars["Encrypted"]))
        XCTAssert(app.buttons["Encrypted"].waitForExistence(timeout: 5))
    }

    func testAMessageWaitsForItsTimeAndIsADraftAgainOnceItIsOpened() {
        let app = XCUIApplication.merle(samples: 50)
        app.schedule("Lisbon in March", for: "Tomorrow")
        let toast = app.text(containing: "Scheduled for tomorrow at ")
        XCTAssert(toast.waitForExistence(timeout: 5))
        // Right away it can be undone, and nothing needs saying.
        app.buttons["Undo"].tap()
        XCTAssert(app.textFields["Subject"].waitForExistence(timeout: 5))
        let notice = app.staticTexts["It won't be sent until you send or schedule it again."]
        XCTAssertFalse(notice.exists)
        app.buttons["Send later"].tap()
        XCTAssert(app.staticTexts["Merle has to be open on this iPhone to send it. If it isn't, it goes out when Merle is next opened."].waitForExistence(timeout: 5))
        app.choose("Next week")

        app.openMailbox("Scheduled")
        XCTAssert(app.staticTexts["1 waiting"].exists)
        let message = app.row(from: "Lisbon in March")
        XCTAssert(message.waitForExistence(timeout: 5))
        message.press(forDuration: 1)
        app.buttons["Change time"].tap()
        app.choose("Tomorrow")
        XCTAssert(app.text(containing: "Tomorrow, ").waitForExistence(timeout: 5))

        XCTAssert(message.wait(for: \.isHittable, toEqual: true, timeout: 5))
        message.tap()
        XCTAssert(notice.waitForExistence(timeout: 5))
        app.buttons["Close"].tap()
        XCTAssert(app.staticTexts["Nothing due to leave."].waitForExistence(timeout: 5))
        app.openMailbox("Drafts")
        XCTAssert(message.waitForExistence(timeout: 5))
        // With nothing in it, the mailbox isn't there.
        app.buttons["Mailboxes"].tap()
        XCTAssert(app.row(from: "Archive").waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: "Scheduled").exists)
    }

    /// Through mobile/fake-mail-server.py: undone, nothing went out; sent now, the message leaves its time.
    func testUndoOpensTheMessageAgain() {
        let app = XCUIApplication.merle()
        app.signIn()
        app.buttons["Open inbox"].tap()
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        app.compose(to: ["ada@example.org"])
        app.fill(app.textFields["Subject"], with: "Thursday")
        app.fill(app.textViews["Message"], with: "I will be there.")
        app.buttons["Send"].tap()
        XCTAssert(app.buttons["Undo"].waitForExistence(timeout: 5))
        XCTAssert(app.staticTexts["Sending"].exists)
        app.buttons["Undo"].tap()
        XCTAssert(app.textViews["Message"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.textViews["Message"].value as? String, "I will be there.")
        app.sendLater("Tomorrow")

        app.openMailbox("Scheduled")
        let message = app.row(from: "Thursday")
        XCTAssert(message.waitForExistence(timeout: 5))
        message.press(forDuration: 1)
        app.buttons["Send now"].tap()
        XCTAssert(app.staticTexts["Sent"].waitForExistence(timeout: 20))
        XCTAssert(message.waitForNonExistence(timeout: 5))
    }

    /// The made-up account has no password on this phone, which the notice above the list says as well.
    func testWhatWaitsWithoutAPasswordSaysThatItDoes() {
        let app = XCUIApplication.merle(samples: 50)
        app.schedule("Lisbon in March", for: "Next week")
        app.openMailbox("Scheduled")
        let message = app.row(from: "Lisbon in March")
        XCTAssert(message.waitForExistence(timeout: 5))
        message.press(forDuration: 1)
        app.buttons["Send now"].tap()
        XCTAssert(app.text(containing: "When online").waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Goes out once the server is reachable"].exists)
        let reason = NSPredicate(format: "label == %@", "This phone no longer has the password of bea@example.org.")
        XCTAssertGreaterThanOrEqual(app.staticTexts.matching(reason).count, 2)
    }

    func testAScheduledMessageIsDeleted() {
        let app = XCUIApplication.merle(samples: 50)
        app.schedule("Lisbon in March", for: "Next week")
        app.openMailbox("Scheduled")
        let message = app.row(from: "Lisbon in March")
        XCTAssert(message.waitForExistence(timeout: 5))
        message.swipeLeft()
        app.buttons["Delete"].tap()
        XCTAssert(app.buttons["Delete message"].waitForExistence(timeout: 5))
        app.buttons["Delete message"].firstMatch.tap()
        XCTAssert(app.staticTexts["Message deleted"].waitForExistence(timeout: 5))
        XCTAssertFalse(message.exists)
    }
}

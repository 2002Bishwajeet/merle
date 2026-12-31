import XCTest

@MainActor
final class ComposeUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// Written, formatted, and there again after the app was ended without a word.
    func testADraftOutlivesTheApp() {
        let app = XCUIApplication.merle(samples: 50)
        app.compose()
        let to = app.textFields["To"]
        app.fill(to, with: "mar")
        let marek = app.row(from: "marek@example.org")
        XCTAssert(marek.waitForExistence(timeout: 5))
        marek.tap()
        XCTAssert(app.buttons["Remove Marek Dvořák"].waitForExistence(timeout: 5))
        app.fill(app.textFields["Subject"], with: "Lisbon in March\n")
        let message = app.textViews["Message"]
        message.typeText("The night train on ")
        app.buttons["Formatting"].tap()
        app.switches["Bold"].tap()
        message.typeText("Thursday")
        XCTAssertEqual(app.switches["Bold"].value as? String, "On")
        app.switches["Bulleted list"].tap()
        message.typeText("\n")
        XCTAssert(message.wait(for: \.stringValue, toEqual: "• The night train on Thursday\n• ", timeout: 5))
        message.typeText("milk")
        let written = "• The night train on Thursday\n• milk"
        XCTAssertEqual(message.value as? String, written)
        // What is typed is kept within a third of a second.
        Thread.sleep(forTimeInterval: 1)

        app.terminate()
        app.launch()
        XCTAssert(message.waitForExistence(timeout: 15), "the draft didn't open again")
        XCTAssertEqual(message.value as? String, written)
        XCTAssertEqual(app.textFields["Subject"].value as? String, "Lisbon in March")

        app.buttons["Close"].tap()
        XCTAssert(app.staticTexts["Saved in Drafts"].waitForExistence(timeout: 5))
        app.buttons["Mailboxes"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Drafts'")).firstMatch.tap()
        let draft = app.row(from: "Lisbon in March")
        XCTAssert(draft.waitForExistence(timeout: 5))
        draft.tap()
        XCTAssert(message.waitForExistence(timeout: 5))
        app.buttons["Delete draft"].tap()
        app.sheets.buttons["Delete draft"].firstMatch.tap()
        XCTAssert(draft.waitForNonExistence(timeout: 5))
    }

    func testAnAnswerShowsWhatItAnswers() {
        let app = XCUIApplication.merle(samples: 50)
        let row = app.row(from: "Inès")
        XCTAssert(row.waitForExistence(timeout: 15))
        row.tap()
        XCTAssert(app.text(containing: "The street door code").waitForExistence(timeout: 10))
        app.buttons["Reply"].firstMatch.tap()
        XCTAssert(app.textViews["Message"].waitForExistence(timeout: 5))
        let quoted = app.buttons.matching(NSPredicate(format: "label CONTAINS 'wrote, '")).firstMatch
        quoted.tap()
        XCTAssert(app.text(containing: "> ").waitForExistence(timeout: 5))
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'To'")).firstMatch.tap()
        let subject = app.textFields["Subject"]
        XCTAssert(subject.waitForExistence(timeout: 5))
        XCTAssert((subject.value as? String)?.hasPrefix("Re: ") == true)
    }

    /// Through mobile/fake-mail-server.py: one message goes out, and one the server refuses comes back with the reason.
    func testSending() {
        let app = XCUIApplication.merle()
        app.signIn()
        app.buttons["Open inbox"].tap()
        // The first sync is done.
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))

        app.compose()
        app.fill(app.textFields["To"], with: "ada@example.org\n")
        app.fill(app.textFields["Subject"], with: "Thursday")
        app.fill(app.textViews["Message"], with: "I will be there.")
        app.buttons["Send"].tap()
        // The first ten seconds are for Undo.
        XCTAssert(app.staticTexts["Sent"].waitForExistence(timeout: 30))

        app.compose()
        app.fill(app.textFields["To"], with: "refused@example.org\n")
        app.fill(app.textViews["Message"], with: "Is this you?")
        app.buttons["Send"].tap()
        XCTAssert(app.staticTexts["It has no subject."].waitForExistence(timeout: 5))
        app.buttons["Send anyway"].firstMatch.tap()
        XCTAssert(app.buttons["Open message"].waitForExistence(timeout: 30))
        app.buttons["Open message"].tap()
        XCTAssertEqual(app.textViews["Message"].value as? String, "Is this you?")
        XCTAssert(app.text(containing: "nobody here has that address").exists)
        app.buttons["Close"].tap()
        XCTAssertFalse(app.buttons["Open message"].exists)
    }
}

extension XCUIApplication {
    func compose() {
        XCTAssert(buttons["Compose"].waitForExistence(timeout: 15))
        buttons["Compose"].tap()
        XCTAssert(textFields["To"].waitForExistence(timeout: 5))
    }

    func compose(to people: [String]) {
        compose()
        textFields["To"].tap()
        // One after the other: what the field holds is read too late to clear it in between.
        for person in people { textFields["To"].typeText("\(person)\n") }
    }

    /// Writes a message about `subject` to go out at `time`.
    func schedule(_ subject: String, for time: String) {
        compose(to: ["nora@example.org"])
        fill(textFields["Subject"], with: subject)
        sendLater(time)
    }

    func sendLater(_ time: String) {
        buttons["Send later"].tap()
        choose(time)
    }
}

private extension XCUIElement {
    var stringValue: String? { value as? String }
}

import XCTest

@MainActor
final class ReaderUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private let invoice = "Invoice 218"
    private let posters = "Two proofs of the winter poster"
    private let programme = "Sketch of the programme"

    /// Back on the list without the email, whose toast says `words`, until Undo.
    private func expectGone(_ email: String, saying words: String, in app: XCUIApplication) {
        XCTAssert(app.text(containing: words).waitForExistence(timeout: 5), "it doesn't say \(words)")
        XCTAssert(app.buttons["Compose"].waitForExistence(timeout: 5), "the reader is still open")
        XCTAssert(app.row(from: email).waitForNonExistence(timeout: 5))
        app.buttons["Undo"].tap()
        XCTAssert(app.row(from: email).waitForExistence(timeout: 5), "Undo didn't bring it back")
    }

    // MARK: Files

    func testAFileOpensInTheSystemsViewerAndIsShared() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(invoice, in: "Updates")
        let file = app.row(from: "Invoice 218.pdf, PDF")
        XCTAssert(file.waitForExistence(timeout: 10))
        file.tap()
        XCTAssert(app.closeViewer(of: "Invoice 218"), "the viewer didn't open")
        app.buttons["Share Invoice 218.pdf"].tap()
        XCTAssert(app.otherElements["ActivityListView"].waitForExistence(timeout: 10), "the share sheet didn't open")
        // The system fills it from a program of its own, slowly the first time on a new simulator.
        XCTAssert(app.buttons["Print"].waitForExistence(timeout: 60) || app.cells["Print"].exists, "the share sheet stayed empty")
    }

    /// Through mobile/fake-mail-server.py, which has a film that comes slowly and takes the answer.
    func testFilesAndAnInvitationOfAServer() {
        let app = XCUIApplication.merle()
        app.signIn(as: "files")
        app.buttons["Open inbox"].tap()
        app.openEmail("The engine is ready")
        let programme = app.row(from: "Programme.pdf, PDF")
        XCTAssert(programme.waitForExistence(timeout: 10))
        XCTAssert(programme.label.contains("on the server"), programme.label)

        app.row(from: "Rehearsal.mov, MOV").tap()
        let stop = app.buttons["Stop getting Rehearsal.mov"]
        XCTAssert(stop.waitForExistence(timeout: 5))
        XCTAssert(app.progressIndicators.firstMatch.exists || app.row(from: "Getting Rehearsal.mov").exists, "it doesn't say how far it is")
        stop.tap()
        XCTAssert(stop.waitForNonExistence(timeout: 2))
        XCTAssert(app.buttons["Share Rehearsal.mov"].exists)

        programme.tap()
        XCTAssert(app.closeViewer(of: "Programme"), "the viewer didn't open")
        XCTAssertFalse(app.row(from: "Programme.pdf, PDF").label.contains("on the server"))

        XCTAssert(app.text(containing: "This is a program, so Merle doesn't open it.").exists)
        XCTAssertFalse(app.row(from: "Setup.exe, EXE").exists, "a program can be opened")

        app.buttons["Accept"].tap()
        XCTAssert(app.staticTexts["Sent"].waitForExistence(timeout: 20), "the answer didn't reach the server")
        XCTAssert(app.buttons["Accept"].isSelected)
        XCTAssert(app.text(containing: "You accepted.").exists)
    }

    // MARK: Invitations

    func testAnInvitationIsAnsweredAndOpensInTheCalendar() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(programme)
        XCTAssert(app.text(containing: "Your answer goes to marek@example.org").waitForExistence(timeout: 10))
        XCTAssert(app.text(containing: "Studio 2").waitForExistence(timeout: 5))
        app.buttons["Maybe"].tap()
        XCTAssert(app.text(containing: "You answered maybe.").waitForExistence(timeout: 5))
        XCTAssert(app.buttons["Maybe"].isSelected)
        XCTAssertFalse(app.buttons["Accept"].isSelected)
        app.buttons["Open in calendar"].tap()
        XCTAssert(app.closeViewer(of: "Invitation"), "the calendar file didn't open")
    }

    // MARK: Filing

    func testSnoozingLeavesTheReaderAndUndoBringsItBack() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(posters, in: "Updates")
        app.more("Snooze…")
        app.row(from: "Tomorrow").tap()
        expectGone(posters, saying: "Snoozed until tomorrow", in: app)

        app.openEmail(posters, in: "Updates")
        app.more("Snooze…")
        app.buttons["Pick a date and time…"].tap()
        let snooze = app.buttons["Snooze"]
        XCTAssert(snooze.waitForExistence(timeout: 5))
        XCTAssert(app.datePickers.firstMatch.exists)
        snooze.tap()
        expectGone(posters, saying: "Snoozed until", in: app)
    }

    func testMovingAndJunkLeaveTheReaderAndUndoBringsItBack() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(posters, in: "Updates")
        app.more("Move…")
        XCTAssert(app.buttons["Sent"].waitForExistence(timeout: 5))
        let inbox = app.buttons.matching(NSPredicate(format: "label == 'Inbox' AND identifier != 'BackButton'")).firstMatch
        XCTAssertFalse(inbox.exists, "it offers the folder it is in")
        XCTAssertFalse(app.buttons["Updates, Here"].isEnabled, "it offers the tab it is under")
        app.buttons["Archive"].firstMatch.tap()
        expectGone(posters, saying: "Moved to Archive", in: app)

        app.openEmail(posters, in: "Updates")
        app.more("Move…")
        app.choose("Promotions")
        expectGone(posters, saying: "Moved to Promotions", in: app)

        app.openEmail(posters, in: "Updates")
        app.more("Junk")
        expectGone(posters, saying: "Moved to Junk", in: app)
    }

    func testJunkSaysSoAndGoesBackToTheInbox() {
        let app = XCUIApplication.merle(samples: 50)
        app.openMailbox("Junk")
        app.openEmail("Your parcel is waiting for a fee")
        XCTAssert(app.text(containing: "This looks like junk").waitForExistence(timeout: 10))
        XCTAssert(app.text(containing: "Images never load in junk mail.").waitForExistence(timeout: 5))
        app.buttons["Not junk"].tap()
        expectGone("Your parcel is waiting for a fee", saying: "Moved to Inbox", in: app)
    }

    func testMarkingUnreadLeavesTheReader() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(invoice, in: "Updates")
        app.more("Mark unread")
        XCTAssert(app.row(from: "Unread, Paola Conti").waitForExistence(timeout: 5))
    }

    // MARK: Leaving a list and printing

    func testUnsubscribingAsksFirst() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(posters, in: "Updates")
        app.more("Unsubscribe…")
        let asked = app.alerts["Unsubscribe from Atelier Vasseur?"]
        XCTAssert(asked.waitForExistence(timeout: 5))
        XCTAssert(asked.staticTexts["An email asking to unsubscribe is sent to leave@vasseur.example from your address."].exists)
        XCTAssert(asked.buttons["Cancel"].tap(untilGone: asked))
        XCTAssertFalse(app.text(containing: "is on its way").waitForExistence(timeout: 2), "it was sent all the same")

        app.more("Unsubscribe…")
        XCTAssert(asked.waitForExistence(timeout: 5))
        XCTAssert(asked.buttons["Send email"].tap(untilGone: asked))
        XCTAssert(app.text(containing: "The unsubscribe email to leave@vasseur.example is on its way.").waitForExistence(timeout: 5))
    }

    func testAnEmailIsPrinted() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail(invoice, in: "Updates")
        // Also after something else covered the reader.
        app.buttons["Reply"].firstMatch.tap()
        XCTAssert(app.textViews["Message"].waitForExistence(timeout: 5))
        app.buttons["Close"].firstMatch.tap()
        XCTAssert(app.buttons["More"].waitForExistence(timeout: 5))
        app.more("Print…")
        XCTAssert(app.text(containing: "Printer").waitForExistence(timeout: 20), "the print sheet didn't open")
    }

    func testPrintingAnEncryptedEmailAsksFirst() {
        let app = XCUIApplication.merle(samples: 50)
        app.openEmail("Signed copy for your records")
        app.more("Print…")
        let asked = app.alerts["Print “Signed copy for your records”?"]
        XCTAssert(asked.waitForExistence(timeout: 5))
        XCTAssert(asked.staticTexts["This message was encrypted. The paper won't be: anyone who finds it can read it."].exists)
        XCTAssert(asked.buttons["Cancel"].tap(untilGone: asked))
        XCTAssertFalse(app.text(containing: "Printer").waitForExistence(timeout: 3), "it went on all the same")

        app.more("Print…")
        XCTAssert(asked.buttons["Print…"].tap(untilGone: asked))
        XCTAssert(app.text(containing: "Printer").waitForExistence(timeout: 20), "the print sheet didn't open")
    }
}

private extension XCUIApplication {
    /// Closes the system's viewer once it shows the file called `name`; false when it doesn't open.
    func closeViewer(of name: String) -> Bool {
        let close = buttons["QLOverlayDoneButtonAccessibilityIdentifier"]
        return close.waitForExistence(timeout: 15) && navigationBars[name].waitForExistence(timeout: 15) && close.tap(untilGone: close)
    }
}

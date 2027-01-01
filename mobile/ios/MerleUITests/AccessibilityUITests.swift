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
        // The page before is still sliding away until then.
        XCTAssert(app.buttons["Get started"].waitForNonExistence(timeout: 5))
        try audit(app)
        app.fill(app.textFields["Email address"], with: "bea@merle.invalid\n")
        XCTAssert(app.staticTexts["Servers and password"].waitForExistence(timeout: 30))
        XCTAssert(app.textFields["Email address"].waitForNonExistence(timeout: 5))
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
        let row = app.row(from: "Inès")
        XCTAssert(row.waitForExistence(timeout: 15))
        try audit(app)
        row.tap()
        XCTAssert(app.buttons["Star"].waitForExistence(timeout: 10))
        try audit(app)
        app.buttons["Reply"].firstMatch.tap()
        XCTAssert(app.textViews["Message"].waitForExistence(timeout: 5))
        try audit(app)
    }

    func testReading() throws { try read(XCUIApplication.merle(samples: 50)) }

    func testReadingAtTheLargestText() throws {
        try read(XCUIApplication.merle(samples: 50, textSize: "UICTContentSizeCategoryAccessibilityXXXL"))
    }

    private func read(_ app: XCUIApplication) throws {
        app.openEmail("Sketch of the programme")
        XCTAssert(app.buttons["Accept"].waitForExistence(timeout: 10))
        try audit(app)
        app.buttons["More"].tap()
        XCTAssert(app.buttons["Move…"].waitForExistence(timeout: 5))
        // The email shows through behind each menu and sheet, where nothing can be reached.
        try audit(app, except: .elementDetection)
        app.buttons["Move…"].tap()
        XCTAssert(app.buttons["Archive"].waitForExistence(timeout: 5))
        try audit(app, except: .elementDetection)
        app.buttons["Close"].tap()
        app.more("Snooze")
        XCTAssert(app.buttons["Pick a date and time…"].waitForExistence(timeout: 5))
        try audit(app, except: .elementDetection)
    }

    func testJunk() throws {
        let app = XCUIApplication.merle(samples: 50)
        app.openMailbox("Junk")
        app.openEmail("Your parcel is waiting for a fee")
        XCTAssert(app.buttons["Not junk"].waitForExistence(timeout: 10))
        try audit(app)
    }

    func testSearching() throws {
        let app = XCUIApplication.merle(samples: 50)
        app.search(for: "lisbon\n")
        XCTAssert(app.buttons["Search on server"].waitForExistence(timeout: 10))
        try audit(app)
        app.search(for: "zeppelin")
        XCTAssert(app.buttons["Clear"].waitForExistence(timeout: 10))
        try audit(app)
        app.buttons["Clear"].tap()
        XCTAssert(app.buttons["Clear all"].waitForExistence(timeout: 5))
        try audit(app)
    }

    func testSendingLater() throws { try sendLater(XCUIApplication.merle(samples: 50)) }

    func testSendingLaterAtTheLargestText() throws {
        try sendLater(XCUIApplication.merle(samples: 50, textSize: "UICTContentSizeCategoryAccessibilityXXXL"))
    }

    func testSelectingAndTheInboxTabs() throws { try sort(XCUIApplication.merle(samples: 50)) }

    func testSelectingAndTheInboxTabsAtTheLargestText() throws {
        try sort(XCUIApplication.merle(samples: 50, textSize: "UICTContentSizeCategoryAccessibilityXXXL"))
    }

    private func sort(_ app: XCUIApplication) throws {
        app.openTabs()
        try audit(app)
        for _ in 0..<8 where !app.buttons["Add a tab"].isHittable { app.scroll() }
        app.buttons["Add a tab"].tap()
        app.fill(app.textFields["Name"], with: "Choir")
        app.buttons["Add"].tap()
        app.fill(app.textFields["Add to From"], with: "nora@example.org\n")
        XCTAssert(app.buttons["Remove Nora Lindqvist"].waitForExistence(timeout: 5))
        try audit(app)
        // Before anything is said in a toast, which takes half the screen at the largest text.
        for _ in 0..<2 { app.navigationBars.buttons.firstMatch.tap() }
        try audit(app)
        app.openMailbox("Inbox")

        app.select(["Keys to the flat"])
        try audit(app)
        app.buttons["Move"].tap()
        XCTAssert(app.staticTexts["Tabs"].waitForExistence(timeout: 5))
        // The list shows through behind each sheet, where nothing can be reached.
        try audit(app, except: .elementDetection)
        app.buttons["Close"].tap()
        app.buttons["Snooze"].tap()
        app.choose("Tomorrow")
        XCTAssert(app.buttons["Undo"].waitForExistence(timeout: 5))
        app.openMailbox("Snoozed")
        XCTAssert(app.row(from: "Keys to the flat").waitForExistence(timeout: 5))
        try audit(app)
        app.openAccounts()
        XCTAssert(app.row(from: "Add account").waitForExistence(timeout: 5))
        try audit(app, except: .elementDetection)
    }

    private func sendLater(_ app: XCUIApplication) throws {
        app.compose(to: ["Paola Conti <paola@example.net>"])
        app.fill(app.textFields["Subject"], with: "Lisbon in March")
        app.buttons["Not encrypted"].tap()
        XCTAssert(app.buttons["Look for Paola's key"].waitForExistence(timeout: 5))
        // The message shows through behind each sheet, where nothing can be reached.
        try audit(app, except: .elementDetection)
        app.buttons["Close"].firstMatch.tap()
        app.buttons["Send later"].tap()
        XCTAssert(app.row(from: "Tomorrow").waitForExistence(timeout: 5))
        try audit(app, except: .elementDetection)
        app.row(from: "Tomorrow").tap()
        XCTAssert(app.buttons["Undo"].waitForExistence(timeout: 5))
        try audit(app)
        app.openMailbox("Scheduled")
        XCTAssert(app.row(from: "Lisbon in March").waitForExistence(timeout: 5))
        try audit(app)
    }

    func testSettings() throws { try settings(XCUIApplication.merle(samples: 50)) }

    func testSettingsAtTheLargestText() throws {
        try settings(XCUIApplication.merle(samples: 50, textSize: "UICTContentSizeCategoryAccessibilityXXXL"))
    }

    private func settings(_ app: XCUIApplication) throws {
        app.openSettings()
        XCTAssert(app.row(from: "Add account").waitForExistence(timeout: 5))
        try audit(app)
        app.openSetting("bea@example.org")
        XCTAssert(app.textFields["Name others see"].waitForExistence(timeout: 5))
        try audit(app)
        for _ in 0..<6 where !app.buttons["Servers and password"].isHittable { app.scroll() }
        app.buttons["Servers and password"].tap()
        XCTAssert(app.secureTextFields["App password"].waitForExistence(timeout: 5))
        try audit(app)
        app.goBack()
        app.goBack()
        for page in ["Appearance", "Inbox", "Notifications", "About"] {
            app.openSetting(page)
            try audit(app)
            app.goBack()
            XCTAssert(app.staticTexts["Settings"].waitForExistence(timeout: 5))
        }
    }

    func testWriting() throws {
        let app = XCUIApplication.merle(samples: 50)
        app.compose()
        app.fill(app.textFields["To"], with: "nora@example.org,")
        XCTAssert(app.buttons["Remove nora@example.org"].waitForExistence(timeout: 5) || app.buttons["Remove Nora Lindqvist"].exists)
        try audit(app)
        app.buttons["Formatting"].tap()
        try audit(app)
    }
}

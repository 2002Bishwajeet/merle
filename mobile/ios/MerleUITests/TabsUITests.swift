import XCTest

@MainActor
final class TabsUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func tab(_ name: String, in app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(name), ")).firstMatch
    }

    func testTabsAreMovedAndHidden() {
        let app = XCUIApplication.merle(samples: 50)
        XCTAssert(app.buttons["Updates"].waitForExistence(timeout: 15))
        app.openTabs()
        XCTAssert(app.text(containing: "What no tab takes stays in Primary.").exists)
        XCTAssertFalse(app.buttons["Hide Primary"].exists)
        app.buttons["Hide Social"].tap()
        XCTAssert(app.buttons["Show Social"].waitForExistence(timeout: 5))
        XCTAssert(tab("Social", in: app).label.contains("its mail is in Primary"))

        let (updates, forums) = (tab("Updates", in: app), tab("Forums", in: app))
        XCTAssertLessThan(updates.frame.minY, forums.frame.minY)
        updates.press(forDuration: 1, thenDragTo: forums, withVelocity: .slow, thenHoldForDuration: 0.5)
        let isBelow = NSPredicate { _, _ in updates.frame.minY > self.tab("Promotions", in: app).frame.minY }
        wait(for: [expectation(for: isBelow, evaluatedWith: nil)], timeout: 5)

        app.navigationBars.buttons.firstMatch.tap()
        app.openMailbox("Inbox")
        XCTAssert(app.buttons["Promotions"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Social"].exists)
        XCTAssertLessThan(app.buttons["Promotions"].frame.minX, app.buttons["Updates"].frame.minX)
    }

    func testATabIsMadeGetsRulesAndIsDeleted() {
        let app = XCUIApplication.merle(samples: 50)
        app.openTabs()
        app.buttons["Add a tab"].tap()
        app.name("updates", then: "Add")
        XCTAssert(app.staticTexts["There is a tab called Updates already."].waitForExistence(timeout: 5))
        app.name("Choir", then: "Add")
        XCTAssert(app.staticTexts["A message comes here when any of these is true."].waitForExistence(timeout: 5))
        XCTAssert(app.text(containing: "Nothing in your Inbox matches yet.").waitForExistence(timeout: 5))

        app.fill(app.textFields["Add to From"], with: "nora@example.org")
        XCTAssert(app.text(containing: "1 message in your Inbox belongs here").waitForExistence(timeout: 5), "it waits for Return")
        app.textFields["Add to From"].typeText("\n")
        XCTAssert(app.buttons["Remove Nora Lindqvist"].waitForExistence(timeout: 5))
        app.fill(app.textFields["Add to Subject has"], with: "invoice")
        XCTAssert(app.text(containing: "2 messages in your Inbox belong here").waitForExistence(timeout: 5))
        // Leaving the field keeps it as well.
        app.fill(app.textFields["Add to Mailing list"], with: "choeur.example.org\n")
        XCTAssert(app.buttons["Remove invoice"].waitForExistence(timeout: 5))
        XCTAssert(app.buttons["Remove choeur.example.org"].waitForExistence(timeout: 5))
        app.buttons["Remove invoice"].tap()
        XCTAssert(app.buttons["Remove invoice"].waitForNonExistence(timeout: 5))

        app.buttons["Rename Choir"].tap()
        app.name("Chorus", then: "Rename")
        XCTAssert(app.buttons["Rename Chorus"].waitForExistence(timeout: 5))
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(tab("Chorus", in: app).waitForExistence(timeout: 5))
        XCTAssert(tab("Chorus", in: app).label.contains("A sender, a mailing list"), tab("Chorus", in: app).label)

        tab("Chorus", in: app).tap()
        XCTAssert(app.buttons["Delete tab…"].waitForExistence(timeout: 5))
        app.buttons["Delete tab…"].tap()
        XCTAssert(app.text(containing: "Its messages go to the next tab that takes them, or back to Primary.").waitForExistence(timeout: 5))
        app.buttons["Delete tab"].firstMatch.tap()
        XCTAssert(app.text(containing: "“Chorus” deleted").waitForExistence(timeout: 5))
        XCTAssert(tab("Chorus", in: app).waitForNonExistence(timeout: 5))
        app.buttons["Undo"].tap()
        XCTAssert(tab("Chorus", in: app).waitForExistence(timeout: 5))
    }

    func testARuleStillBeingTypedIsKeptByGoingBack() {
        let app = XCUIApplication.merle(samples: 50)
        app.openTabs()
        app.buttons["Add a tab"].tap()
        app.name("Choir", then: "Add")
        app.fill(app.textFields["Add to Subject has"], with: "rehearsal")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(app.staticTexts["Inbox tabs"].waitForExistence(timeout: 5))
        tab("Choir", in: app).tap()
        XCTAssert(app.buttons["Remove rehearsal"].waitForExistence(timeout: 5))
    }

    func testATabLeadsToItsMail() {
        let app = XCUIApplication.merle(samples: 50)
        app.openTabs()
        tab("Updates", in: app).tap()
        XCTAssert(app.staticTexts["Receipts, bookings, codes and notices"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Delete tab…"].exists || app.textFields["Add to From"].exists, "it has no rules")
        let learns = app.switches.firstMatch
        XCTAssertEqual(learns.value as? String, "1")
        learns.switches.firstMatch.tap()
        wait(for: [expectation(for: NSPredicate(format: "value == '0'"), evaluatedWith: learns)], timeout: 5)
        app.text(containing: "in your Inbox belong").tap()
        XCTAssert(app.buttons["Updates"].wait(for: \.isSelected, toEqual: true, timeout: 5))
        XCTAssert(app.row(from: "Invoice 218").waitForExistence(timeout: 5))
    }
}

private extension XCUIApplication {
    /// Types a tab's name into the sheet that asks for it.
    func name(_ name: String, then action: String) {
        let field = textFields["Name"]
        XCTAssert(field.waitForExistence(timeout: 5))
        fill(field, with: name)
        // Typing by a test hides the keyboard for a moment, and the sheet slides up again with it.
        buttons[action].waitUntilStill()
        buttons[action].tap()
    }
}

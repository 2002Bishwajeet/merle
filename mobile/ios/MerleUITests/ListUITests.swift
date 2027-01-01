import XCTest

/// Selecting, swiping, and what waits for its time.
@MainActor
final class ListUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private let (minutes, lisbon) = ("Minutes from Thursday", "Lisbon in March")

    func testHeldRowsAreArchivedTogetherAndUndoBringsThemBack() {
        let app = XCUIApplication.merle(samples: 200)
        app.select([minutes, lisbon])
        XCTAssert(app.navigationBars["2 selected"].exists)
        XCTAssert(app.row(from: minutes).isSelected && !app.row(from: "Inès").isSelected)
        XCTAssertFalse(app.buttons["Compose"].exists || app.searchFields.firstMatch.exists, "the bar for the selected rows is in their place")
        app.buttons["Archive"].tap()
        XCTAssert(app.staticTexts["2 archived"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: minutes).exists || app.row(from: lisbon).exists)
        XCTAssert(app.buttons["Compose"].waitForExistence(timeout: 5), "selecting goes on")
        app.buttons["Undo"].tap()
        XCTAssert(app.row(from: minutes).waitForExistence(timeout: 5) && app.row(from: lisbon).waitForExistence(timeout: 5))
    }

    func testSelectingEndsWithItsLastRowAndByItsButton() {
        let app = XCUIApplication.merle(samples: 200)
        app.select([minutes])
        app.row(from: minutes).tap()
        XCTAssert(app.navigationBars["Inbox"].waitForExistence(timeout: 5))
        app.select([minutes])
        app.buttons["Select all"].tap()
        XCTAssert(app.navigationBars["1 selected"].waitForNonExistence(timeout: 5))
        XCTAssert(app.row(from: "Inès").isSelected)
        app.buttons["Stop selecting"].tap()
        XCTAssert(app.navigationBars["Inbox"].waitForExistence(timeout: 5))
        // A tap opens again.
        app.row(from: minutes).tap()
        XCTAssert(app.buttons["Star"].waitForExistence(timeout: 10))
    }

    func testScrollingSelectsNothing() {
        let app = XCUIApplication.merle(samples: 200)
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 15))
        app.scroll()
        app.scroll()
        XCTAssertFalse(app.row(from: "Inès").exists)
        XCTAssert(app.buttons["Compose"].exists)
    }

    /// In a bar of their own they and the large title pushed each other as it came back, and the mail shook under the finger.
    func testTheTabsArePartOfTheListAndStayInSight() {
        let app = XCUIApplication.merle(samples: 200)
        let tab = app.collectionViews.buttons["Primary"]
        XCTAssert(tab.waitForExistence(timeout: 15))
        XCTAssertLessThan(tab.frame.maxY, app.row(from: "Inès").frame.minY)
        app.scroll()
        app.scroll()
        XCTAssert(tab.isHittable)
        app.collectionViews.buttons["Updates"].tap()
        XCTAssert(app.row(from: minutes).waitForNonExistence(timeout: 5))
        XCTAssert(tab.isHittable)
    }

    func testSelectedRowsAreSnoozedMovedAndStarred() {
        let app = XCUIApplication.merle(samples: 200)
        app.select([minutes, lisbon])
        app.buttons["Snooze"].tap()
        app.choose("Tomorrow")
        XCTAssert(app.text(containing: "2 snoozed until tomorrow").waitForExistence(timeout: 5))
        app.buttons["Undo"].tap()

        app.select([minutes, lisbon])
        app.buttons["Move"].tap()
        XCTAssert(app.staticTexts["Folders"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Primary, Here"].isEnabled, "they are there")
        app.buttons.matching(identifier: "Promotions").allElementsBoundByIndex.first(where: \.isHittable)?.tap()
        XCTAssert(app.staticTexts["2 moved to Promotions"].waitForExistence(timeout: 5))
        XCTAssert(app.row(from: minutes).waitForNonExistence(timeout: 5))
        app.buttons["Undo"].tap()

        app.select([minutes, lisbon])
        app.buttons["More"].tap()
        app.choose("Star")
        XCTAssert(app.staticTexts["2 starred"].waitForExistence(timeout: 5))
        XCTAssert(app.row(from: minutes).label.hasSuffix("Starred"))

        app.select([minutes])
        app.buttons["Mark unread"].tap()
        XCTAssert(app.staticTexts["Marked as unread"].waitForExistence(timeout: 5))
        XCTAssert(app.row(from: minutes).label.hasPrefix("Unread"))
    }

    func testSwipesDoWhatWasChosen() {
        let app = XCUIApplication.merle(samples: 200, preferences: ["swipeLeading": "star", "swipeTrailing": "snooze"])
        let row = app.row(from: minutes)
        XCTAssert(row.waitForExistence(timeout: 15))
        row.swipeRight()
        app.buttons["Star"].firstMatch.tap()
        XCTAssert(app.staticTexts["Starred"].waitForExistence(timeout: 5))
        row.swipeLeft()
        XCTAssertFalse(app.buttons["Archive"].exists)
        app.buttons["Snooze"].firstMatch.tap()
        app.choose("Tomorrow")
        XCTAssert(app.text(containing: "Snoozed until tomorrow").waitForExistence(timeout: 5))
        XCTAssert(row.waitForNonExistence(timeout: 5))
    }

    func testWhatIsSnoozedWaitsInItsOwnMailbox() {
        let app = XCUIApplication.merle(samples: 200)
        for (row, time) in [(minutes, "Tomorrow"), (lisbon, "Next week")] {
            app.select([row])
            app.buttons["Snooze"].tap()
            app.choose(time)
            XCTAssert(app.text(containing: "Snoozed until").waitForExistence(timeout: 5))
        }
        app.openMailbox("Snoozed")
        XCTAssert(app.staticTexts["2 waiting"].waitForExistence(timeout: 5))
        XCTAssert(app.text(containing: "Tomorrow, ").exists)
        XCTAssertLessThan(app.row(from: minutes).frame.minY, app.row(from: lisbon).frame.minY)

        app.row(from: lisbon).swipeLeft()
        app.buttons["Change time"].tap()
        app.choose("Tomorrow")
        XCTAssert(app.text(containing: "Snoozed until tomorrow").waitForExistence(timeout: 5))

        app.row(from: minutes).press(forDuration: 1)
        app.buttons["Back to Inbox now"].tap()
        XCTAssert(app.staticTexts["1 waiting"].waitForExistence(timeout: 5))
        app.row(from: lisbon).tap()
        XCTAssert(app.buttons["More"].waitForExistence(timeout: 10))
        app.navigationBars.buttons.firstMatch.tap()
        app.openMailbox("Inbox")
        XCTAssert(app.row(from: minutes).waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: lisbon).exists)
    }

    func testAnEmptyDraftsSaysWhatItIsFor() {
        let app = XCUIApplication.merle(samples: 50)
        app.openMailbox("Drafts")
        app.select(["Questions about the lease"])
        XCTAssertFalse(app.buttons["Archive"].isEnabled, "a draft isn't archived")
        app.buttons["Delete"].tap()
        XCTAssert(app.staticTexts["Nothing half-written."].waitForExistence(timeout: 5))
        XCTAssert(app.staticTexts["Close a letter before sending it and it waits here."].exists)
    }
}

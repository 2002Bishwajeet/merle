import XCTest

@MainActor
final class SearchUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// Found, read where it was found, and there again among the last searches, which can be removed.
    func testAFoundEmailOpensAndItsSearchIsKept() {
        let app = XCUIApplication.merle(samples: 50)
        app.search(for: "winter")
        XCTAssert(app.row(from: "Two proofs of the winter poster").waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: "Inès").exists, "VoiceOver still reads the list below the search")
        app.search(for: "lisbon")
        let row = app.row(from: "Eleven hours is a book and a half")
        XCTAssert(row.waitForExistence(timeout: 5))
        XCTAssert(app.staticTexts["6 messages on this iPhone"].exists)
        row.tap()
        // Folded it would be one button.
        XCTAssert(app.text(containing: "Eleven hours is a book and a half").waitForExistence(timeout: 10))
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(row.waitForExistence(timeout: 5))
        XCTAssertEqual(app.keyboards.count, 0)

        app.buttons["close"].tap()
        XCTAssert(app.buttons["Compose"].waitForExistence(timeout: 5))
        XCTAssert(app.row(from: "Inès").exists)
        app.searchFields.firstMatch.tap()
        XCTAssert(app.buttons["lisbon"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["winter"].exists, "it was only typed")
        app.buttons["lisbon"].tap()
        XCTAssert(row.waitForExistence(timeout: 5))

        for words in ["lease", "parcel"] {
            app.search(for: words + "\n")
            XCTAssert(app.text(containing: "on this iPhone").waitForExistence(timeout: 5))
        }
        app.buttons["Clear text"].tap()
        app.buttons["lease"].swipeLeft()
        app.buttons["Remove"].tap()
        XCTAssert(app.buttons["lease"].waitForNonExistence(timeout: 5))
        XCTAssert(app.buttons["parcel"].exists)
        app.buttons["Clear all"].tap()
        XCTAssert(app.buttons["parcel"].waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Clear all"].exists)
    }

    func testLeavingASearchComesBackToWhereTheListWas() {
        let app = XCUIApplication.merle(samples: 200)
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 15))
        app.swipeUp()
        app.swipeUp()
        XCTAssertFalse(app.row(from: "Inès").exists)
        let row = app.collectionViews.buttons.element(boundBy: 3).label
        app.search(for: "lisbon")
        XCTAssert(app.staticTexts["6 messages on this iPhone"].waitForExistence(timeout: 5))
        app.buttons["close"].tap()
        XCTAssert(app.row(from: row).waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: "Inès").exists)

        // Only once: an email read further down leaves the list there.
        app.swipeUp()
        app.swipeUp()
        XCTAssertFalse(app.row(from: row).exists)
        let further = app.collectionViews.buttons.element(boundBy: 3)
        let words = further.label
        further.tap()
        XCTAssert(app.buttons["Star"].waitForExistence(timeout: 10))
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssert(app.buttons["Compose"].waitForExistence(timeout: 5))
        XCTAssert(app.row(from: words).waitForExistence(timeout: 5))
        XCTAssertFalse(app.row(from: row).exists)
    }

    /// With text so large that what is above it fills the screen.
    func testAConversationOpensAtTheEmailFound() {
        let app = XCUIApplication.merle(samples: 50, textSize: "UICTContentSizeCategoryAccessibilityXXXL")
        app.search(for: "book and a half\n")
        let row = app.row(from: "Eleven hours is a book and a half")
        XCTAssert(row.waitForExistence(timeout: 5))
        row.tap()
        let words = app.text(containing: "Eleven hours is a book and a half")
        XCTAssert(words.waitForExistence(timeout: 10))
        XCTAssert(words.wait(for: \.isHittable, toEqual: true, timeout: 5), "it is off the screen")
        XCTAssertLessThan(app.staticTexts["Lisbon in March"].firstMatch.frame.maxY, 0, "it opened at the top")
    }

    func testNothingInOneFolderOffersEveryFolder() {
        let app = XCUIApplication.merle(samples: 50)
        app.search(for: "parcel fee")
        XCTAssert(app.row(from: "Your parcel is waiting for a fee").waitForExistence(timeout: 5))
        app.buttons["Inbox"].tap()
        XCTAssert(app.staticTexts["Nothing on this iPhone for “parcel fee”"].waitForExistence(timeout: 5))
        XCTAssert(app.buttons["Search on server"].exists)
        app.buttons["Search every folder"].tap()
        XCTAssert(app.row(from: "Your parcel is waiting for a fee").waitForExistence(timeout: 5))
        XCTAssert(app.buttons["Every folder"].isSelected)

        app.search(for: "zeppelin")
        XCTAssert(app.staticTexts["Nothing on this iPhone for “zeppelin”"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Search every folder"].exists)
        app.buttons["Clear"].tap()
        XCTAssertEqual(app.searchFields.firstMatch.value as? String, "Search mail")
    }

    /// Against mobile/fake-mail-server.py.
    func testWhatOnlyTheServerHasSaysWhenItOpens() {
        let app = XCUIApplication.merle()
        app.signIn()
        app.buttons["Open inbox"].tap()
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        app.search(for: "engine\n")
        let added = app.row(from: "The engine, letter 40")
        XCTAssert(added.waitForExistence(timeout: 10))
        XCTAssertGreaterThan(added.frame.minY, app.row(from: "The engine is ready").frame.maxY - 1)
        added.tap()
        XCTAssert(app.text(containing: "It opens once Inbox has it on this iPhone").waitForExistence(timeout: 5))
        app.row(from: "The engine is ready").tap()
        XCTAssert(app.text(containing: "Come and see it turn on Thursday.").waitForExistence(timeout: 10))
    }
}

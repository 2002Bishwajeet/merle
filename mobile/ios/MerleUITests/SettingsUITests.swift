import XCTest

/// Settings: what is chosen shows on every screen and is there again after a restart, and an account comes off the phone.
@MainActor
final class SettingsUITests: XCTestCase {
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    override func setUp() { continueAfterFailure = false }

    func testALookIsKeptAndTheListFollowsIt() {
        let app = XCUIApplication.merle(samples: 50)
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 15))
        XCTAssertGreaterThanOrEqual(app.row(from: "Inès").frame.height, 72)
        app.openSettings("Appearance")
        app.buttons["Dusk"].tap()
        app.buttons["Orange"].tap()
        app.scroll()
        app.buttons["Compact, More messages at once"].tap()
        XCTAssert(app.buttons["Compact, More messages at once"].isSelected && !app.buttons["Comfortable, Two lines and a photo"].isSelected)
        app.goBack()
        XCTAssert(app.buttons["Appearance, Dusk"].waitForExistence(timeout: 5))
        app.goBack()
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 5))
        XCTAssertLessThan(app.row(from: "Inès").frame.height, 50)

        app.terminate()
        app.launch()
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 15))
        XCTAssertLessThan(app.row(from: "Inès").frame.height, 50)
        app.openSettings("Appearance")
        XCTAssert(app.buttons["Dusk"].isSelected && app.buttons["Orange"].isSelected && !app.buttons["Blue"].isSelected)
    }

    func testMailIsHiddenInTheAppSwitcherOnceThatIsChosen() {
        let app = XCUIApplication.merle(samples: 50)
        let cover = app.images["Merle"]
        app.openMailbox("Archive")
        app.showSwitcher()
        XCTAssertFalse(cover.exists)
        app.activate()

        app.openSettings()
        let hides = app.switches.matching(NSPredicate(format: "label CONTAINS 'Hide mail in the app switcher'")).firstMatch
        for _ in 0..<4 where !hides.isHittable { app.scroll() }
        XCTAssertEqual(hides.value as? String, "0")
        hides.switches.firstMatch.tap()
        XCTAssertEqual(hides.value as? String, "1")

        app.terminate()
        app.launch()
        XCTAssert(app.buttons["Mailboxes"].waitForExistence(timeout: 15))
        XCTAssertFalse(cover.exists)
        app.buttons["Mailboxes"].tap()
        XCTAssert(app.row(from: "Inbox tabs…").waitForExistence(timeout: 5))
        app.showSwitcher()
        XCTAssert(cover.waitForExistence(timeout: 5), "the mailboxes can be seen")
        app.activate()
        XCTAssert(cover.waitForNonExistence(timeout: 5))
        XCTAssert(app.row(from: "Inbox tabs…").wait(for: \.isHittable, toEqual: true, timeout: 5))
    }

    func testTheReaderFollowsTheLook() {
        let app = XCUIApplication.merle(samples: 50)
        app.openSettings("Appearance")
        for (look, accent, sheet, words) in [("Light", "Green", 0xFFFFFF, 0x15803D), ("Dusk", "Orange", 0x151A21, 0xFB923C)] {
            app.buttons[look].tap()
            app.buttons[accent].tap()
            app.goBack()
            app.goBack()
            app.openEmail("Sketch of the programme")
            XCTAssert(app.buttons["Open in calendar"].waitForExistence(timeout: 10))
            XCTAssertGreaterThan(app.share(of: sheet), 0.2, "the letter, \(look)")
            XCTAssertGreaterThan(app.buttons["Open in calendar"].share(of: words), 0.01, "words in \(accent)")
            app.goBack()
            app.openSettings("Appearance")
        }
    }

    func testSelectingSnoozedDraftsAndTabsFollowTheLook() {
        let app = XCUIApplication.merle(samples: 200)
        let (minutes, lisbon, accent) = ("Minutes from Thursday", "Lisbon in March", 0xFB923C)
        app.buttons["Compose"].tap()
        app.fill(app.textFields["Subject"], with: "Porto")
        app.buttons["Close"].tap()
        app.openSettings("Appearance")
        app.buttons["Dusk"].tap()
        app.buttons["Orange"].tap()
        app.scroll()
        app.buttons["Compact, More messages at once"].tap()
        app.goBack()
        app.goBack()

        app.select([minutes])
        XCTAssertGreaterThan(app.row(from: minutes).share(of: 0x1E3350), 0.5, "the row")
        XCTAssertGreaterThan(app.row(from: minutes).share(of: accent), 0.0005, "its mark")
        app.buttons["Move"].tap()
        XCTAssert(app.buttons["Primary, Here"].waitForExistence(timeout: 5))
        app.buttons["Close"].tap()
        app.buttons["Snooze"].tap()
        app.choose("Tomorrow")
        XCTAssert(app.text(containing: "Snoozed until").waitForExistence(timeout: 5))

        app.openMailbox("Snoozed")
        XCTAssertLessThan(app.row(from: minutes).frame.height, 50)
        app.row(from: minutes).swipeLeft()
        XCTAssert(app.buttons["Change time"].waitForExistence(timeout: 5))
        XCTAssertGreaterThan(app.buttons["Change time"].share(of: 0xC2410C), 0.3, "what a swipe shows")
        app.openMailbox("Drafts")
        XCTAssertLessThan(app.row(from: "Porto").frame.height, 50)
        app.openMailbox("Inbox")
        XCTAssert(app.row(from: lisbon).waitForExistence(timeout: 5))
        app.openAccounts()
        app.buttons["Close"].tap()

        app.openTabs()
        XCTAssertGreaterThan(app.share(of: 0x0F1318), 0.1, "behind the tabs")
        XCTAssertGreaterThan(app.share(of: 0x151A21), 0.2, "the tabs")
    }

    func testWhatASwipeDoesAndTheTimeToUndoAreChosen() {
        let app = XCUIApplication.merle(samples: 50)
        app.openSettings("Inbox")
        XCTAssert(app.buttons["Inbox tabs"].waitForExistence(timeout: 5))
        app.buttons["Swipe left, Archive"].tap()
        app.buttons["Star"].tap()
        XCTAssert(app.buttons["Swipe left, Star"].waitForExistence(timeout: 5))
        app.goBack()
        app.row(from: "Undo send").tap()
        app.buttons["20 s"].tap()
        XCTAssert(app.row(from: "leaves., 20 s").waitForExistence(timeout: 5))
        app.goBack()
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 5))
        app.row(from: "Inès").swipeLeft()
        XCTAssert(app.buttons["Star"].waitForExistence(timeout: 5) || app.row(from: "Inès").label.contains("Starred"))
        app.openSettings()
        XCTAssert(app.row(from: "leaves., 20 s").waitForExistence(timeout: 5))
    }

    func testAnAccountIsRenamedTestedAndRemoved() {
        let app = XCUIApplication.merle(samples: 50)
        app.addAccount("second")
        XCTAssert(app.staticTexts["Your mail is here"].waitForExistence(timeout: 30))
        app.buttons["Open inbox"].tap()
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        app.openSettings("second@merle.invalid")
        app.fill(app.textFields["Name others see"], with: "Second Post\n")
        XCTAssert(app.staticTexts["Second Post"].waitForExistence(timeout: 5))
        app.buttons["Test the connection"].tap()
        XCTAssert(app.buttons["Test the connection, Works"].waitForExistence(timeout: 20))

        app.buttons["Servers and password"].tap()
        app.fill(app.secureTextFields["App password"], with: "wrong")
        app.buttons["Save"].tap()
        XCTAssert(app.text(containing: "127.0.0.1 refused this password.").waitForExistence(timeout: 20))
        XCTAssert(app.buttons["Try again"].exists)
        app.fill(app.secureTextFields["App password"], with: "right-password")
        app.buttons["Try again"].tap()
        XCTAssert(app.buttons["Remove account…"].waitForExistence(timeout: 20))

        app.buttons["Remove account…"].tap()
        XCTAssert(app.text(containing: "The mail on the server stays.").waitForExistence(timeout: 5))
        app.buttons["Remove account"].tap()
        XCTAssert(app.row(from: "Bea").waitForExistence(timeout: 20))
        XCTAssert(app.row(from: "Second Post").waitForNonExistence(timeout: 5))
        app.goBack()
        XCTAssert(app.row(from: "Inès").waitForExistence(timeout: 10))
        XCTAssertFalse(app.row(from: "Ada Lovelace").exists)

        // Without its last account it is as new.
        app.openSettings("bea@example.org")
        app.scroll()
        app.buttons["Remove account…"].tap()
        app.buttons["Remove account"].tap()
        XCTAssert(app.buttons["Get started"].waitForExistence(timeout: 10))
    }

    /// The system asks once in the life of an install: a phone that never asked is refused first here, then allowed in the
    /// system's settings, and one that allowed them already goes on from there.
    func testNotificationsAreAllowedAndATapOpensTheirEmail() {
        let app = XCUIApplication.merle(preferences: ["checks": "YES"])
        app.signIn(as: "later-\(UUID().uuidString.prefix(8).lowercased())")
        app.buttons["Open inbox"].tap()
        XCTAssert(app.row(from: "Ada Lovelace").waitForExistence(timeout: 20))
        app.openSettings("Notifications")
        let on = app.switches.firstMatch
        XCTAssert(on.waitForExistence(timeout: 5) && on.value as? String == "0")
        XCTAssertFalse(app.staticTexts["What it shows"].exists)
        on.switches.firstMatch.tap()
        let refuse = springboard.alerts.buttons.firstMatch
        if refuse.waitForExistence(timeout: 5) { refuse.tap() }
        let refused = app.text(containing: "This iPhone doesn't let Merle show notifications.")
        if refused.waitForExistence(timeout: 3) {
            XCTAssertEqual(on.value as? String, "0", "the switch goes back")
            app.buttons["Open Settings"].tap()
            allowNotifications()
            app.activate()
            XCTAssert(refused.waitForNonExistence(timeout: 5))
            on.switches.firstMatch.tap()
        }
        XCTAssert(app.staticTexts["What it shows"].waitForExistence(timeout: 5))
        XCTAssertEqual(on.value as? String, "1")
        app.goBack()
        app.goBack()

        // Finding the others on the server has the first of them in the inbox from now on.
        app.search(for: "engine\n")
        XCTAssert(app.row(from: "The engine, letter").waitForExistence(timeout: 20))
        XCUIDevice.shared.press(.home)
        let notice = springboard.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'The engine, letter 2'")).firstMatch
        XCTAssert(notice.waitForExistence(timeout: 40))
        notice.tap()
        XCTAssert(app.buttons["Reply"].firstMatch.waitForExistence(timeout: 10))
        XCTAssert(app.staticTexts["The engine, letter 2"].waitForExistence(timeout: 10), "it opens the one it is about")
        app.goBack()
        XCTAssert(app.row(from: "The engine, letter 2").waitForExistence(timeout: 10))
    }

    private func allowNotifications() {
        let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
        XCTAssert(settings.wait(for: .runningForeground, timeout: 20))
        let allow = settings.switches["Allow Notifications"]
        if !allow.waitForExistence(timeout: 10) {
            // The simulator's Settings stays on the page it was on.
            settings.terminate()
            settings.launch()
            for page in ["Apps", "Merle", "Notifications"] {
                let row = settings.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", page)).firstMatch
                _ = row.waitForExistence(timeout: 5)
                // Settings' search field floats over the rows at the bottom and takes their taps.
                let clear = settings.frame.height * 0.85
                for _ in 0..<6 where !(row.exists && row.isHittable && row.frame.midY < clear) { settings.scroll() }
                // A tap on a list that is still moving only stops it.
                XCTAssert(row.tap(untilGone: row), "still on the page with \(page)")
            }
        }
        XCTAssert(allow.waitForExistence(timeout: 10))
        allow.switches.firstMatch.tap()
    }

    func testAboutSaysWhatMerleIsMadeOf() {
        let app = XCUIApplication.merle(samples: 20)
        app.openSettings("About")
        XCTAssert(app.staticTexts["Open code. Sealed letters."].waitForExistence(timeout: 5))
        let version = NSPredicate(format: "label MATCHES 'Version, [0-9]+[.][0-9]+[.][0-9]+.*'")
        XCTAssert(app.descendants(matching: .any).matching(version).firstMatch.exists)
        for _ in 0..<3 where !app.row(from: "Copy details for a report").isHittable { app.scroll() }
        app.row(from: "Copy details for a report").tap()
        XCTAssert(app.row(from: "Copied").waitForExistence(timeout: 5))
        app.buttons["Licences"].tap()
        XCTAssert(app.text(containing: "MIT").waitForExistence(timeout: 10))
    }
}

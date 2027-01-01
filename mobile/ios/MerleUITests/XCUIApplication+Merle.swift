import XCTest

extension XCUIApplication {
    /// The app on a store of its own, empty or with `samples` made-up conversations, with `preferences` chosen.
    static func merle(samples: Int = 0, textSize: String? = nil, preferences: [String: String] = [:]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-store", UUID().uuidString, "-samples", String(samples), "-toast", "60", "-AppleLanguages", "(en)", "-AppleLocale", "en_GB"]
        if let textSize { app.launchArguments += ["-UIPreferredContentSizeCategoryName", textSize] }
        app.launchArguments += preferences.flatMap { ["-\($0)", $1] }
        // Else every element a query looks at is written to the test's log, for minutes on a busy Mac.
        app.launchEnvironment = ["OS_ACTIVITY_MODE": "disable"]
        app.launch()
        return app
    }

    /// Signs in to mobile/fake-mail-server.py with `password`.
    func enterServers(as name: String = "bea", password: String) {
        buttons["Get started"].tap()
        answer(as: name, password: password)
    }

    /// Signs in to mobile/fake-mail-server.py as another account.
    func addAccount(_ name: String) {
        openAccounts()
        choose("Add account")
        answer(as: name, password: "right-password")
    }

    func openAccounts() {
        XCTAssert(buttons["Accounts"].waitForExistence(timeout: 15))
        buttons["Accounts"].tap()
    }

    func closePopover() { otherElements["PopoverDismissRegion"].firstMatch.tap() }

    /// Opens Settings, and there the page called `page`.
    func openSettings(_ page: String? = nil) {
        openAccounts()
        choose("Settings")
        XCTAssert(staticTexts["Settings"].waitForExistence(timeout: 5))
        guard let page else { return }
        openSetting(page)
    }

    /// Opens the page called `name` from Settings. The way back to the list may have the same name.
    func openSetting(_ name: String) {
        let row = scrollViews.buttons.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch
        for _ in 0..<8 where !row.isHittable { scroll() }
        row.tap()
        XCTAssert(staticTexts["Settings"].waitForNonExistence(timeout: 5))
    }

    func goBack() { navigationBars.buttons.firstMatch.tap() }

    func openTabs() {
        XCTAssert(buttons["Mailboxes"].waitForExistence(timeout: 15))
        buttons["Mailboxes"].tap()
        choose("Inbox tabs…")
        XCTAssert(staticTexts["Inbox tabs"].waitForExistence(timeout: 5))
    }

    /// Holds the first of `rows` and taps the others.
    func select(_ rows: [String]) {
        XCTAssert(row(from: rows[0]).waitForExistence(timeout: 15))
        row(from: rows[0]).press(forDuration: 1)
        for name in rows.dropFirst() { row(from: name).tap() }
        XCTAssert(navigationBars["\(rows.count) selected"].waitForExistence(timeout: 5))
    }

    private func answer(as name: String, password: String) {
        fill(textFields["Email address"], with: "\(name)@merle.invalid\n")
        XCTAssert(secureTextFields["App password"].waitForExistence(timeout: 30))
        fill(secureTextFields["App password"], with: password)
        fill(textFields["Incoming, IMAP"], with: "127.0.0.1")
        fill(textFields["Port"].firstMatch, with: "31994")
        fill(textFields["Outgoing, SMTP"], with: "127.0.0.1")
        fill(textFields.matching(identifier: "Port").element(boundBy: 1), with: "31466")
        endTyping()
        buttons["Sign in"].tap()
    }

    func signIn(as name: String = "bea") {
        enterServers(as: name, password: "right-password")
        XCTAssert(staticTexts["Your mail is here"].waitForExistence(timeout: 30))
    }

    /// Types `text` in the search field in place of what it holds.
    func search(for text: String) {
        XCTAssert(searchFields.firstMatch.waitForExistence(timeout: 15))
        if buttons["Clear text"].exists { buttons["Clear text"].tap() } else { searchFields.firstMatch.tap() }
        searchFields.firstMatch.typeText(text)
    }

    func row(from name: String) -> XCUIElement {
        buttons.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch
    }

    /// Taps the row with `name` once it is there.
    func choose(_ name: String) {
        XCTAssert(row(from: name).waitForExistence(timeout: 5), "no \(name)")
        row(from: name).tap()
    }

    func openMailbox(_ name: String) {
        // They are the page behind the list, and what follows the tabs' own page.
        if !navigationBars["Mailboxes"].exists {
            XCTAssert(buttons["Mailboxes"].waitForExistence(timeout: 15))
            buttons["Mailboxes"].tap()
        }
        let mailbox = buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
        XCTAssert(mailbox.waitForExistence(timeout: 5))
        mailbox.tap()
        XCTAssert(navigationBars[name].waitForExistence(timeout: 5))
    }

    /// Opens the email whose line has `words`, in the list or under the Inbox's `tab`; it may be further down.
    func openEmail(_ words: String, in tab: String? = nil) {
        let row = row(from: words)
        XCTAssert(buttons["Compose"].waitForExistence(timeout: 15))
        if let tab { buttons[tab].tap() }
        // The lines come a moment after the page, and would be scrolled past.
        _ = row.waitForExistence(timeout: 2)
        // A row counts as hittable under the search field and under the title too, where a tap doesn't reach it, and
        // asking it of one that is off the screen can end the test.
        let (top, bottom) = (frame.height * 0.2, frame.height * 0.9)
        var scrolls = 0
        while !(row.exists && (top..<bottom).contains(row.frame.midY) && row.isHittable), scrolls < 12 {
            scroll(back: row.exists && row.frame.midY < top)
            scrolls += 1
        }
        XCTAssert(row.waitForExistence(timeout: 5), "no email \(words)")
        row.tap()
        XCTAssert(buttons["More"].waitForExistence(timeout: 10))
    }

    /// Scrolls half a screen on, or `back`, and stops there: a swipe goes on by itself, further the busier the Mac is.
    func scroll(back: Bool = false) {
        let (upper, lower) = (coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25)), coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.75)))
        (back ? upper : lower).press(forDuration: 0.05, thenDragTo: back ? lower : upper, withVelocity: .default, thenHoldForDuration: 0.2)
    }

    /// Swipes up from the bottom edge and holds there: the apps that are open, side by side.
    func showSwitcher() {
        let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let (edge, middle) = (screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.999)), screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)))
        edge.press(forDuration: 0.05, thenDragTo: middle, withVelocity: .slow, thenHoldForDuration: 1)
    }

    /// Chooses `action` in the reader's More sheet.
    func more(_ action: String) {
        buttons["More"].tap()
        XCTAssert(buttons[action].waitForExistence(timeout: 5), "More has no \(action)")
        buttons[action].tap()
    }

    func text(containing words: String) -> XCUIElement {
        staticTexts.containing(NSPredicate(format: "label CONTAINS %@", words)).firstMatch
    }

    /// Puts the keyboard away: what is tapped next may be half below what is above it. The keyboard's own Done would
    /// send what is there.
    func endTyping() {
        if buttons["Done"].exists, !keyboards.buttons["Done"].exists { buttons["Done"].tap() }
    }

    func fill(_ field: XCUIElement, with text: String) {
        XCTAssert(field.waitForExistence(timeout: 5), "no \(field)")
        let isTypedIn = NSPredicate(format: "hasKeyboardFocus == true").evaluate(with: field)
        if !isTypedIn { endTyping() }
        field.tap()
        if let there = field.value as? String, !there.isEmpty, there != field.placeholderValue {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: there.count))
        }
        field.typeText(text)
    }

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

extension XCTestCase {
    /// Apple's audit of the screen, each finding with the element it is about. It can't measure text over glass, and
    /// takes text that wraps as it grows for clipped: contrast is docs/DESIGN.md's, and screenshots at the largest
    /// size show what is cut off.
    @MainActor func audit(_ app: XCUIApplication, except skipped: XCUIAccessibilityAuditType = []) throws {
        let measurable = XCUIAccessibilityAuditType.all.subtracting([.contrast, .dynamicType, .textClipped]).subtracting(skipped)
        try app.performAccessibilityAudit(for: measurable) { issue in
            let element = issue.element
            // The keyboard is the system's.
            if app.keyboards.count > 0, let element, element.frame.minY >= app.keyboards.firstMatch.frame.minY - 50 { return true }
            // So is the button in a search field.
            if element?.label == "Clear text" { return true }
            // The step mark only informs, and an address is as readable as its owner made it.
            if issue.auditType == .hitRegion, element?.elementType == .other { return true }
            if issue.auditType == .sufficientElementDescription, element?.label.contains("@") == true { return true }
            let about = element.map { "\($0.elementType.rawValue) \"\($0.label)\" \($0.frame)" } ?? "no element"
            XCTFail("\(issue.compactDescription): \(about)\n\(issue.detailedDescription)")
            return true
        }
    }
}

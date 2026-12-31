import XCTest

extension XCUIElement {
    /// Taps what closes `shown`, again if need be: the system lets a tap go while something is still coming up.
    func tap(untilGone shown: XCUIElement) -> Bool {
        for _ in 0..<5 where shown.exists {
            tap()
            if shown.waitForNonExistence(timeout: 2) { return true }
        }
        return false
    }
}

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

    func waitUntilStill() {
        // A sheet rests for a moment between going down and coming up again.
        var (before, still) = (frame, 0)
        for _ in 0..<15 where still < 3 {
            usleep(300_000)
            still = frame == before ? still + 1 : 0
            before = frame
        }
    }
}

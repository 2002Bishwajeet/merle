import UIKit

extension UIApplication {
    /// Closes whatever is shown over the page, wherever that was asked for.
    func closeSheets() {
        for case let scene as UIWindowScene in connectedScenes { scene.keyWindow?.rootViewController?.dismiss(animated: false) }
    }

    /// Waits until what closes or opens has done so. A page opened while search still closes can get lost.
    func settle() async {
        let end = ContinuousClock.now + .seconds(2)
        repeat {
            try? await Task.sleep(for: .milliseconds(50))
        } while ContinuousClock.now < end && connectedScenes.contains { ($0 as? UIWindowScene)?.keyWindow?.rootViewController?.isMoving == true }
    }
}

private extension UIViewController {
    var isMoving: Bool { transitionCoordinator != nil || children.contains(where: \.isMoving) }
}

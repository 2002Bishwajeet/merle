import UIKit

extension UIApplication {
    /// Closes whatever is shown over the page, wherever that was asked for.
    func closeSheets() {
        for case let scene as UIWindowScene in connectedScenes { scene.keyWindow?.rootViewController?.dismiss(animated: false) }
    }
}

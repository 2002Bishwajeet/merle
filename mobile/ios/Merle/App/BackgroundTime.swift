import UIKit

/// The time the system gives the app after it left the screen, until it takes it back.
@MainActor
protocol BackgroundTime {
    func beginBackgroundTask(expirationHandler: (@MainActor @Sendable () -> Void)?) -> UIBackgroundTaskIdentifier
    func endBackgroundTask(_ identifier: UIBackgroundTaskIdentifier)
}

extension UIApplication: BackgroundTime {}

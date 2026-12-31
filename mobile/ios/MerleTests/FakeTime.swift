import UIKit

@testable import Merle

/// The time in the background, which ends when a test says so.
@MainActor
final class FakeTime: BackgroundTime {
    /// Times begun and not ended yet. The system ends an app that has one left when they are over.
    private(set) var held: Set<UIBackgroundTaskIdentifier> = []
    private(set) var ended = 0
    /// The system gives none.
    var isRefused = false
    private var begun = 0
    private var expired: [@MainActor () -> Void] = []

    func beginBackgroundTask(expirationHandler: (@MainActor @Sendable () -> Void)?) -> UIBackgroundTaskIdentifier {
        if isRefused { return .invalid }
        begun += 1
        if let expirationHandler { expired.append(expirationHandler) }
        let time = UIBackgroundTaskIdentifier(rawValue: begun)
        held.insert(time)
        return time
    }

    func endBackgroundTask(_ identifier: UIBackgroundTaskIdentifier) {
        ended += 1
        held.remove(identifier)
    }

    /// The system takes them back.
    func expire() { expired.forEach { $0() } }
}

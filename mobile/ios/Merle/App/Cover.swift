import SwiftUI

/// A plain screen over all of Merle whenever it isn't in front, for those who asked for it: the app switcher shows a
/// picture of the app then. It is a window of its own, as a sheet lies over everything in the app's.
@MainActor
final class Cover: NSObject {
    /// What the choice is kept as in the preferences.
    static let key = "hidesMail"
    private let kept: UserDefaults
    private var window: UIWindow?

    init(kept: UserDefaults = .ofThisPhone, news: NotificationCenter = .default) {
        self.kept = kept
        super.init()
        news.addObserver(self, selector: #selector(connect), name: UIScene.willConnectNotification, object: nil)
        news.addObserver(self, selector: #selector(show), name: UIScene.willDeactivateNotification, object: nil)
        news.addObserver(self, selector: #selector(hide), name: UIScene.didActivateNotification, object: nil)
    }

    /// Started by the system to look for new mail, the app has never been in front, and is pictured all the same.
    @objc private func connect(_ news: Notification) {
        if UIApplication.shared.applicationState == .background { show(news) }
    }

    @objc private func show(_ news: Notification) {
        guard kept.bool(forKey: Self.key), window == nil, let scene = news.object as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.windowLevel = .alert + 1
        window.overrideUserInterfaceStyle = UIUserInterfaceStyle(Theme.shared.scheme)
        window.rootViewController = UIHostingController(rootView: CoverView())
        window.isHidden = false
        // At once: the picture can be taken before the next frame.
        window.layoutIfNeeded()
        self.window = window
    }

    @objc private func hide(_: Notification) {
        window?.isHidden = true
        window = nil
    }
}

struct CoverView: View {
    var body: some View {
        Image(.wordmark)
            .resizable()
            .scaledToFit()
            .frame(height: 44)
            .accessibilityLabel("Merle")
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.frame)
            .ignoresSafeArea()
    }
}

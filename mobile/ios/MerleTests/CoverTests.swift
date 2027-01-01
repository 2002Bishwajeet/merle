import SwiftUI
import Testing

@testable import Merle

@MainActor
struct CoverTests {
    @Test func mailIsCoveredWhileTheAppIsNotInFrontForThoseWhoAskedForIt() throws {
        let scene = try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let (kept, news) = (UserDefaults.ofNobody(), NotificationCenter())
        let covers = { scene.windows.filter { $0.rootViewController is UIHostingController<CoverView> && !$0.isHidden } }
        let front = scene.keyWindow
        func leaves() { news.post(name: UIScene.willDeactivateNotification, object: scene) }
        func comesBack() { news.post(name: UIScene.didActivateNotification, object: scene) }

        let cover = Cover(kept: kept, news: news)
        leaves()
        #expect(covers().isEmpty, "it is off until it is chosen")
        comesBack()

        kept.set(true, forKey: Cover.key)
        leaves()
        let window = try #require(covers().first)
        #expect(window.frame == scene.effectiveGeometry.coordinateSpace.bounds && window.windowLevel > .alert, "something is left uncovered")
        #expect(scene.keyWindow === front, "it took the keyboard")
        // The system can say it twice.
        leaves()
        #expect(covers().count == 1)
        comesBack()
        #expect(covers().isEmpty)
        withExtendedLifetime(cover) {}
    }
}

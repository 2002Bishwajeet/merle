import SwiftUI
import Testing

@testable import Merle

/// Buttons pressed the way VoiceOver does it, which doesn't ask what can be touched.
@MainActor
struct PressingTests {
    /// How often its action runs when the only button of `view` is pressed.
    private func press<Content: View>(_ view: (@escaping () -> Void) -> Content) async throws -> Int {
        // SwiftUI tells what is on screen only while something asks, as VoiceOver and the UI tests do.
        let library = dlopen((ProcessInfo.processInfo.environment["IPHONE_SIMULATOR_ROOT"] ?? "") + "/usr/lib/libAccessibility.dylib", RTLD_NOW)
        let asks = unsafeBitCast(try #require(dlsym(library, "_AXSSetAutomationEnabled")), to: (@convention(c) (Int32) -> Void).self)
        asks(1)
        defer { asks(0) }
        var count = 0
        let scene = try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: view { count += 1 })
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        var button: NSObject?
        for _ in 0..<100 where button == nil {
            try await Task.sleep(for: .milliseconds(20))
            button = Self.button(in: host.view)
        }
        _ = try #require(button, "no button").accessibilityActivate()
        try await Task.sleep(for: .milliseconds(50))
        return count
    }

    private static func button(in element: NSObject) -> NSObject? {
        if element.isAccessibilityElement, element.accessibilityTraits.contains(.button) { return element }
        let count = element.accessibilityElementCount()
        let inside = count == NSNotFound ? [] : (0..<count).compactMap { element.accessibilityElement(at: $0) as? NSObject }
        return (inside + ((element as? UIView)?.subviews ?? [])).lazy.compactMap(button).first
    }

    @Test func anAnswerThatWasGivenIsNotGivenAgain() async throws {
        #expect(try await press { AnswerButton(answer: .maybe, isGiven: false, give: $0) } == 1)
        #expect(try await press { AnswerButton(answer: .maybe, isGiven: true, give: $0) } == 0)
    }

    @Test func aBusyButtonDoesNothing() async throws {
        #expect(try await press { MainButton("Sign in", action: $0) } == 1)
        #expect(try await press { MainButton("Sign in", busy: "Signing in", action: $0) } == 0)
        #expect(try await press { OutlinedButton(title: "Look", icon: .search, action: $0) } == 1)
        #expect(try await press { OutlinedButton(title: "Look", icon: .search, busy: "Looking", action: $0) } == 0)
    }
}

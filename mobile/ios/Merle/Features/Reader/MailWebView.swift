import SwiftUI
import WebKit

/// The web view of `MailPage`, as tall as its page.
struct MailWebView: UIViewRepresentable {
    let page: String
    let width: CGFloat
    @Binding var height: CGFloat

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.websiteDataStore = .nonPersistent()
        configuration.dataDetectorTypes = []
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = context.coordinator
        view.allowsLinkPreview = false
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.grow = { height = $0 }
        // WebKit fits a page to the view as it loads, so another width needs it loaded again.
        guard width > 0, coordinator.page != page || coordinator.width != width else { return }
        coordinator.page = page
        coordinator.width = width
        coordinator.watch(view)
        view.loadHTMLString(page, baseURL: nil)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate {
        var page: String?
        var width: CGFloat = 0
        var grow: (CGFloat) -> Void = { _ in }
        private var watching: NSKeyValueObservation?
        private var changes = 0
        private var hasDied = false

        /// The page is as tall as its content, which grows as its images come in. One that measures itself by the
        /// view would grow with it without end, so in the end it stays as it is and scrolls instead.
        func watch(_ view: WKWebView) {
            changes = 0
            view.scrollView.isScrollEnabled = false
            watching = view.scrollView.observe(\.contentSize) { [weak self] scroll, _ in
                MainActor.assumeIsolated {
                    let height = scroll.contentSize.height
                    guard let self, height > 1 else { return }
                    self.changes += 1
                    guard self.changes <= MailPage.mostChanges, height <= MailPage.tallest else {
                        scroll.isScrollEnabled = true
                        return
                    }
                    Task { @MainActor in self.grow(height) }
                }
            }
        }

        /// WebKit ends a page's process when memory is short, which leaves it blank. One that dies again stays so.
        func webViewWebContentProcessDidTerminate(_ view: WKWebView) {
            guard let page, !hasDied else { return }
            hasDied = true
            view.loadHTMLString(page, baseURL: nil)
        }

        func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            if action.navigationType == .other, url.absoluteString == "about:blank" { return .allow }
            if action.navigationType == .linkActivated, MailPage.opens(url) { await UIApplication.shared.open(url) }
            return .cancel
        }
    }
}

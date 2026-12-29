import SwiftUI
import WebKit

/// An HTML email. Rust made the page safe and gave it a policy that lets nothing run; the web view holds to it as
/// well: no scripts, nothing kept, and links open outside the app.
struct MailPage: View {
    let page: String
    @State private var height: CGFloat = 1
    @State private var width: CGFloat = 0
    @ScaledMetric private var percent = 100.0

    var body: some View {
        MailWebView(page: sized, width: width, height: $height)
            .frame(height: height)
            .onGeometryChange(for: CGFloat.self, of: \.size.width) { width = $0 }
    }

    /// The page with its text at the size chosen in Settings, which WebKit leaves to the page.
    private var sized: String {
        guard let style = page.range(of: "<style>") else { return page }
        return page.replacingCharacters(in: style, with: "<style>html{-webkit-text-size-adjust:\(Int(percent))%}")
    }

    fileprivate static let mostChanges = 100
    fileprivate static let tallest: CGFloat = 200_000

    static func opens(_ url: URL) -> Bool { ["http", "https", "mailto"].contains(url.scheme?.lowercased()) }
}

private struct MailWebView: UIViewRepresentable {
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

        func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            if action.navigationType == .other, url.absoluteString == "about:blank" { return .allow }
            if action.navigationType == .linkActivated, MailPage.opens(url) { await UIApplication.shared.open(url) }
            return .cancel
        }
    }
}

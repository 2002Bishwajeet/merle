import WebKit

extension WKWebView {
    /// One that runs no scripts and keeps nothing.
    static func forMail() -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.websiteDataStore = .nonPersistent()
        configuration.dataDetectorTypes = []
        return WKWebView(frame: .zero, configuration: configuration)
    }
}

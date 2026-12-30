import SwiftUI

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

    static let mostChanges = 100
    static let tallest: CGFloat = 200_000

    static func opens(_ url: URL) -> Bool { ["http", "https", "mailto"].contains(url.scheme?.lowercased()) }
}

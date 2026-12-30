import WebKit

/// An email on paper: under its subject, sender and date the page the reader shows, then the names of its files.
@MainActor
final class PaperMail: NSObject, WKNavigationDelegate {
    private let message: OpenedMessage
    private let view = WKWebView.forMail()
    private var waiting: CheckedContinuation<Void, Never>?

    init(_ message: OpenedMessage) { self.message = message }

    /// Lays it out and shows the system's print sheet, unless it isn't wanted any more by then.
    func print(if isWanted: () -> Bool) async {
        let formatter = await formatter()
        guard isWanted() else { return }
        let job = UIPrintInteractionController.shared
        let info = UIPrintInfo.printInfo()
        info.jobName = message.subject ?? String(localized: "No subject")
        job.printInfo = info
        job.printFormatter = formatter
        // The formatter draws from the web view, which stays until then.
        job.present(animated: true) { [self] _, _, _ in
            job.printFormatter = nil
            withExtendedLifetime(self) {}
        }
    }

    func formatter() async -> UIPrintFormatter {
        view.navigationDelegate = self
        view.loadHTMLString(page, baseURL: nil)
        // An image that takes longer stays out.
        let late = Task {
            try await Task.sleep(for: .seconds(10))
            goOn()
        }
        await withCheckedContinuation { waiting = $0 }
        late.cancel()
        let formatter = view.viewPrintFormatter()
        formatter.perPageContentInsets = UIEdgeInsets(top: 36, left: 36, bottom: 36, right: 36)
        return formatter
    }

    private func goOn() {
        waiting?.resume()
        waiting = nil
    }

    func webView(_ view: WKWebView, didFinish _: WKNavigation?) { goOn() }
    func webView(_ view: WKWebView, didFail _: WKNavigation?, withError _: any Error) { goOn() }
    func webView(_ view: WKWebView, didFailProvisionalNavigation _: WKNavigation?, withError _: any Error) { goOn() }
    func webViewWebContentProcessDidTerminate(_ view: WKWebView) { goOn() }

    /// The page Rust made safe keeps its policy, which lets nothing run. Of two policies only what both allow loads,
    /// so images from the network stay off the paper. Nothing in the email can lie over what Merle says around it.
    var page: String {
        switch message.body {
        case .html(var page):
            if let end = page.range(of: "</body>", options: .backwards) { page.insert(contentsOf: "</section>\(foot)", at: end.lowerBound) }
            if let start = page.range(of: "<body>") {
                // No email has a `section`, so nothing in it can close this one. Its margins and floats stay inside.
                page.insert(contentsOf: "\(head)<section style=\"display:flow-root;position:relative;z-index:0\">", at: start.upperBound)
            }
            if let start = page.range(of: "<head>") { page.insert(contentsOf: Self.policy, at: start.upperBound) }
            return page
        case .text(let paragraphs):
            return """
                <!doctype html><html><head>\(Self.policy)<meta charset="utf-8">\
                <style>body{margin:0;color:#19202a;font:16px/1.5 system-ui,sans-serif;overflow-wrap:break-word}\
                p{white-space:pre-wrap}</style></head><body>\(head)\(paragraphs.map { "<p>\($0.asHTML)</p>" }.joined())\(foot)</body></html>
                """
        case .notDownloaded:
            return ""
        }
    }

    private static let policy =
        #"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">"#
    /// What Merle says around the email, above anything in it.
    private static let ours = "position:relative;z-index:1;background:#fff"

    private var head: String {
        let (name, email) = (message.sender.name, message.sender.email)
        let about = [
            name == email ? email : "\(name) <\(email)>",
            message.recipients,
            message.date?.formatted(date: .complete, time: .shortened),
        ]
        return """
            <div style="\(Self.ours)"><h1 style="margin:0;padding:0 0 8px;font:600 22px/1.3 system-ui,sans-serif">\((message.subject ?? String(localized: "No subject")).asHTML)</h1>\
            <div style="margin:0 0 16px;padding:0 0 12px;border-bottom:1px solid #ccc;font:14px/1.5 system-ui,sans-serif">\
            \(about.compactMap(\.self).map(\.asHTML).joined(separator: "<br>"))</div></div>
            """
    }

    private var foot: String {
        guard !message.attachments.isEmpty else { return "" }
        return """
            <div style="\(Self.ours);margin:16px 0 0;padding:12px 0 0;border-top:1px solid #ccc;font:14px/1.5 system-ui,sans-serif">\
            \(message.attachments.map { "\($0.name), \($0.detail)".asHTML }.joined(separator: "<br>"))</div>
            """
    }
}

private extension String {
    var asHTML: String { replacing("&", with: "&amp;").replacing("<", with: "&lt;").replacing(">", with: "&gt;") }
}

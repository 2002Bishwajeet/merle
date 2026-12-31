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
        view.loadHTMLString(await page(), baseURL: nil)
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

    func page() async -> String {
        let message = message
        let subject = message.subject ?? String(localized: "No subject")
        let sent = message.date?.formatted(date: .complete, time: .shortened)
        let files = message.attachments.map { "\($0.name), \($0.detail)" }
        return await (try? blocking { paperPage(message: message, subject: subject, sent: sent, files: files) }) ?? ""
    }
}

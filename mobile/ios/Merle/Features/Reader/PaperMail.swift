import WebKit

/// An email on paper: under its subject, sender and date the page the reader shows, then the names of its files.
@MainActor
final class PaperMail: NSObject, WKNavigationDelegate {
    private let message: OpenedMessage
    private let view = WKWebView.forMail()
    private var waiting: CheckedContinuation<Bool, Never>?

    init(_ message: OpenedMessage) { self.message = message }

    /// Lays it out and shows the system's print sheet, unless it isn't wanted any more by then. False when it couldn't
    /// be laid out.
    func print(if isWanted: () -> Bool) async -> Bool {
        guard let formatter = await formatter() else { return false }
        guard isWanted() else { return true }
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
        return true
    }

    /// Nil rather than one that prints an empty sheet. It waits without a limit: the page has all its images, so only the
    /// system can take long, to start the web view.
    func formatter() async -> UIPrintFormatter? {
        guard let page = await page() else { return nil }
        view.navigationDelegate = self
        view.loadHTMLString(page, baseURL: nil)
        guard await withCheckedContinuation({ waiting = $0 }) else { return nil }
        let formatter = view.viewPrintFormatter()
        formatter.perPageContentInsets = UIEdgeInsets(top: 36, left: 36, bottom: 36, right: 36)
        return formatter
    }

    private func ended(isLaidOut: Bool) {
        waiting?.resume(returning: isLaidOut)
        waiting = nil
    }

    func webView(_ view: WKWebView, didFinish _: WKNavigation?) { ended(isLaidOut: true) }
    func webView(_ view: WKWebView, didFail _: WKNavigation?, withError _: any Error) { ended(isLaidOut: false) }
    func webView(_ view: WKWebView, didFailProvisionalNavigation _: WKNavigation?, withError _: any Error) {
        ended(isLaidOut: false)
    }
    func webViewWebContentProcessDidTerminate(_ view: WKWebView) { ended(isLaidOut: false) }

    /// Nil before its text is on this phone.
    func page() async -> String? {
        let message = message
        let subject = message.subject ?? String(localized: "No subject")
        let sent = message.date?.formatted(date: .complete, time: .shortened)
        let files = message.attachments.map { "\($0.name), \($0.detail)" }
        return try? await blocking { paperPage(message: message, subject: subject, sent: sent, files: files) }
    }
}

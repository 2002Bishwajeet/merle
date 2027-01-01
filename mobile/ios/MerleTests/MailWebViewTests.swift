import Network
import Synchronization
import Testing
import WebKit

@testable import Merle

/// What the web view lets an email do, whatever its page says: Rust makes it safe before, and here that is not relied on.
@MainActor
struct MailWebViewTests {
    private let coordinator = MailWebView.Coordinator()
    private let view = WKWebView.forMail()

    /// Shows a page with `body` until it stands still.
    private func show(_ page: String) async throws {
        view.navigationDelegate = coordinator
        view.loadHTMLString(page, baseURL: nil)
        try await until { !view.isLoading && view.url != nil }
        try await Task.sleep(for: .milliseconds(300))
    }

    private func page(_ body: String) -> String { "<!doctype html><title>Letter</title><body>\(body)" }

    @Test func noScriptRuns() async throws {
        let scripts = """
            <script>document.title = 'ran'</script><img src="data:," onerror="document.title = 'ran'">\
            <svg onload="document.title = 'ran'"></svg><p id="last">Hello</p>
            """
        try await show(page(scripts))
        #expect(try await view.evaluateJavaScript("document.title") as? String == "Letter")
        #expect(try await view.evaluateJavaScript("document.getElementById('last').innerText") as? String == "Hello", "it wasn't shown")
    }

    @Test func aPageThatWantsToGoElsewhereStaysAndOpensNothing() async throws {
        var opened: [URL] = []
        coordinator.open = { opened.append($0) }
        let (here, asked) = try await server()
        try await show(page("<meta http-equiv=refresh content='0;url=\(here)/'><iframe src='\(here)/'></iframe>"))
        #expect(asked() == 0)
        #expect(view.url?.absoluteString == "about:blank" && view.title == "Letter")
        #expect(opened.isEmpty)
    }

    @Test func aTappedLinkOpensOutsideTheApp() async throws {
        var opened: [String] = []
        coordinator.open = { opened.append($0.absoluteString) }
        let links = ["https://example.org/a", "mailto:nora@example.org", "javascript:document.title='ran'", "file:///etc/passwd", "merle://settings"]
        try await show(page(links.map { "<a href=\"\($0)\">there</a>" }.joined()))
        for place in links.indices {
            _ = try await view.evaluateJavaScript("document.getElementsByTagName('a')[\(place)].click(); 0")
            try await Task.sleep(for: .milliseconds(200))
        }
        #expect(opened == Array(links.prefix(2)))
        #expect(view.url?.absoluteString == "about:blank" && view.title == "Letter", "the email made way for it")
    }

    /// A server on this Mac, and how often it was asked for something.
    private func server() async throws -> (address: String, asked: () -> Int) {
        let asked = Asked()
        let server = try NWListener(using: .tcp)
        server.newConnectionHandler = {
            asked.count.withLock { $0 += 1 }
            $0.cancel()
        }
        server.start(queue: .global())
        try await until { (server.port?.rawValue ?? 0) != 0 }
        // Asking keeps it going.
        return ("https://127.0.0.1:\(try #require(server.port).rawValue)", { withExtendedLifetime(server) { asked.count.withLock { $0 } } })
    }

    private final class Asked: Sendable {
        let count = Mutex(0)
    }

    @Test func nothingIsAskedForBeforeTheImagesAreAllowed() async throws {
        let (here, asked) = try await server()
        let reader = try await open("Two proofs of the winter poster", in: samples())
        guard case .html(let blocked) = reader.newest?.body else { throw CocoaError(.featureUnsupported) }
        // Also when an address is left in it.
        let left = "<img src='\(here)/a.jpg'><link rel=stylesheet href='\(here)/a.css'><div style=\"background:url('\(here)/b.jpg');height:9px\"></div>"
        try await show(blocked.replacing("https://vasseur.example", with: here).replacing("</body>", with: left + "</body>"))
        #expect(asked() == 0)

        await reader.loadImages(of: try #require(reader.newest))
        guard case .html(let allowed) = reader.newest?.body else { throw CocoaError(.featureUnsupported) }
        view.loadHTMLString(allowed.replacing("https://vasseur.example", with: here), baseURL: nil)
        try await until { asked() > 0 }
    }
}

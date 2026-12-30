import PDFKit
import Testing
import UIKit

@testable import Merle

@MainActor
struct PaperMailTests {
    /// The words on the paper `message` prints on.
    private func printed(_ message: OpenedMessage) async throws -> String {
        let paper = PaperMail(message)
        let renderer = UIPrintPageRenderer()
        renderer.addPrintFormatter(await paper.formatter(), startingAtPageAt: 0)
        let sheet = CGRect(x: 0, y: 0, width: 595, height: 842)
        renderer.setValue(sheet, forKey: "paperRect")
        renderer.setValue(sheet, forKey: "printableRect")
        let pages = renderer.numberOfPages
        let data = UIGraphicsPDFRenderer(bounds: sheet).pdfData { context in
            for page in 0..<pages {
                context.beginPage()
                renderer.drawPage(at: page, in: sheet)
            }
        }
        withExtendedLifetime(paper) {}
        return try #require(PDFDocument(data: data)?.string)
    }

    @Test func textIsPrintedUnderWhoWroteItWithItsFiles() async throws {
        let message = try #require(try await open("Invoice 218", in: samples()).newest)
        let words = try await printed(message)
        for expected in ["Invoice 218", "Paola Conti <paola@example.net>", "Attached, with the travel split out", "Invoice 218.pdf, PDF"] {
            #expect(words.contains(expected), "\(expected) isn't in: \(words)")
        }
    }

    @Test func aPageIsPrintedAsItIsShown() async throws {
        let list = try await samples()
        let reader = try await open("Two proofs of the winter poster", in: list)
        let blocked = try #require(reader.newest)
        let words = try await printed(blocked)
        #expect(words.contains("Atelier Vasseur") && words.contains("both proofs are ready"), "\(words)")
        #expect(!PaperMail(blocked).page.contains("https://vasseur.example/proof-a.jpg"))
        await reader.loadImages(of: blocked)
        #expect(PaperMail(try #require(reader.newest)).page.contains("https://vasseur.example/proof-a.jpg"))
    }

    @Test func whatASenderWritesIsNoMarkup() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        message.subject = "<b>Paid</b> & done"
        message.body = .text(paragraphs: ["<script>1 < 2</script>"])
        let page = PaperMail(message).page
        #expect(page.contains("&lt;b&gt;Paid&lt;/b&gt; &amp; done"))
        #expect(page.contains("<p>&lt;script&gt;1 &lt; 2&lt;/script&gt;</p>"))
        let words = try await printed(message)
        #expect(words.contains("<b>Paid</b> & done") && words.contains("<script>1 < 2</script>"), "\(words)")
    }
}

import PDFKit
import Testing
import UIKit
import WebKit

@testable import Merle

@MainActor
struct PaperMailTests {
    /// The words on the paper `message` prints on.
    private func printed(_ message: OpenedMessage) async throws -> String {
        try #require(try await document(message).string)
    }

    /// The top of its first page, `height` points of it.
    private func printedImage(_ message: OpenedMessage, height: CGFloat) async throws -> UIImage {
        let page = try #require(try await document(message).page(at: 0))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: 595, height: height), format: format).image { context in
            context.cgContext.translateBy(x: 0, y: 842)
            context.cgContext.scaleBy(x: 1, y: -1)
            page.draw(with: .mediaBox, to: context.cgContext)
        }
    }

    private func document(_ message: OpenedMessage) async throws -> PDFDocument {
        let paper = PaperMail(message)
        let renderer = UIPrintPageRenderer()
        renderer.addPrintFormatter(try #require(await paper.formatter()), startingAtPageAt: 0)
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
        return try #require(PDFDocument(data: data))
    }

    /// An HTML email as Rust hands it over.
    private func page(_ body: String) -> Body {
        .html(page: "<!doctype html><html><head><style>body{position:relative;margin:0}</style></head><body>\(body)</body></html>")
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
        #expect(try #require(await PaperMail(blocked).page()).contains("https://vasseur.example/proof-a.jpg") == false)
    }

    @Test func imagesFromTheNetworkStayOffThePaper() async throws {
        let reader = try await open("Two proofs of the winter poster", in: samples())
        await reader.loadImages(of: try #require(reader.newest))
        let message = try #require(reader.newest)
        guard case .html(let shown) = message.body else { throw CocoaError(.featureUnsupported) }
        #expect(message.images == .loaded && shown.contains("img-src data: https:"))
        let policy = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\">"
        #expect(try #require(await PaperMail(message).page()).contains(policy))
    }

    @Test func anEmailCannotCoverWhoItIsFrom() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        let cover = "<div style=\"position:absolute;z-index:9;top:-300px;left:0;width:100%;height:4000px;background:#f00;-webkit-print-color-adjust:exact\">Your bank</div>"
        message.body = page(cover)
        let top = try await printedImage(message, height: 110)
        #expect(top.reds == 0, "the email lies over its header")
        message.body = page(#"<div style="background:#f00;-webkit-print-color-adjust:exact;height:4000px"></div>"#)
        #expect(try await printedImage(message, height: 842).reds > 0, "it can't see red")
    }

    /// As the sanitiser can leave it, whose `</div>` closes one that isn't its own.
    @Test func anEmailCannotCloseWhatHoldsIt() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        message.body = page("""
            <li><div><li>x</li></div></li><div style="position:absolute;z-index:9;top:-300px;left:0;width:100%;height:4000px;\
            background:#f00;-webkit-print-color-adjust:exact"></div>
            """)
        #expect(try await printedImage(message, height: 110).reds == 0)
    }

    @Test func anEmailCannotMoveTheFilesOverWhoItIsFrom() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        message.body = page("<div></div>")
        let plain = try await printedImage(message, height: 842).pngData()
        message.body = page(#"<div style="margin-top:-150px"></div>"#)
        #expect(try await printedImage(message, height: 842).pngData() == plain)
    }

    @Test func theFilesDoNotCoverAnEmailThatFloats() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        let block = "width:100%;height:200px;background:#f00;-webkit-print-color-adjust:exact"
        message.body = page("<div style=\"\(block)\"></div>")
        let plain = try await printedImage(message, height: 842).reds
        message.body = page("<div style=\"float:left;\(block)\"></div>")
        #expect(try await printedImage(message, height: 842).reds == plain)
        #expect(plain > 0)
    }

    @Test func nothingIsPrintedOnceItIsNotWanted() async throws {
        let message = try #require(try await open("Invoice 218", in: samples()).newest)
        #expect(await PaperMail(message).print { false })
        #expect(UIPrintInteractionController.shared.printFormatter == nil)
    }

    @Test func anEmailThatIsNotLaidOutIsNotPrintedAsAnEmptySheet() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        let paper = PaperMail(message)
        let ending = Task {
            while !Task.isCancelled {
                paper.webViewWebContentProcessDidTerminate(WKWebView())
                await Task.yield()
            }
        }
        #expect(await !paper.print { true })
        ending.cancel()
        message.body = .notDownloaded
        #expect(await !PaperMail(message).print { true })
        #expect(UIPrintInteractionController.shared.printFormatter == nil)
    }

    @Test func onlyADecryptedEmailIsAskedAbout() async throws {
        let list = try await samples()
        #expect(try await open("Signed copy for your records", in: list).newest?.decrypted == true)
        #expect(try await open("Invoice 218", in: list).newest?.decrypted == false)
        let signed = try #require(try await open("New account number for the roof repair", in: list).newest)
        #expect(signed.protection != nil && !signed.decrypted)
    }

    @Test func whatASenderWritesIsNoMarkup() async throws {
        var message = try #require(try await open("Invoice 218", in: samples()).newest)
        message.subject = "<b>Paid</b> & done"
        message.body = .text(paragraphs: ["<script>1 < 2</script>"])
        let words = try await printed(message)
        #expect(words.contains("<b>Paid</b> & done") && words.contains("<script>1 < 2</script>"), "\(words)")
    }
}

private extension UIImage {
    /// How many of its pixels are red.
    var reds: Int {
        guard let image = cgImage else { return 0 }
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = CGContext(
            data: &pixels, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )
        context?.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return stride(from: 0, to: pixels.count, by: 4).count { pixels[$0] > 200 && pixels[$0 + 1] < 60 && pixels[$0 + 2] < 60 && pixels[$0 + 3] > 200 }
    }
}

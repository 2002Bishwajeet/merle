import SwiftUI

/// Text as it was written, a paragraph at a time, with its web addresses as links.
struct PlainText: View {
    let text: String
    private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

    var body: some View {
        let paragraphs = text.replacing("\r\n", with: "\n").split(separator: /\n[ \t]*\n\s*/)
        // Lazy, as looking for links in a long email takes longer than a frame.
        LazyVStack(alignment: .leading, spacing: 16) {
            ForEach(paragraphs.indices, id: \.self) { paragraph in
                Text(Self.linked(String(paragraphs[paragraph]))).lineSpacing(4).textSelection(.enabled)
            }
        }
        .tint(.cta)
    }

    static func linked(_ text: String) -> AttributedString {
        var linked = AttributedString(text)
        for match in detector?.matches(in: text, range: NSRange(text.startIndex..., in: text)) ?? [] {
            guard let url = match.url, MailPage.opens(url), let range = Range(match.range, in: text),
                let place = Range(range, in: linked)
            else { continue }
            linked[place].link = url
            linked[place].underlineStyle = .single
        }
        return linked
    }
}

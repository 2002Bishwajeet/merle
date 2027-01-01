import Foundation

/// A piece of THIRD_PARTY_NOTICES.md, whose tables are wider than a phone: each row is shown on its own.
enum LicenceNotice: Hashable {
    case heading(String)
    case words(AttributedString)
    case code(source: AttributedString, licence: AttributedString)

    static func all(in markdown: String) -> [LicenceNotice] {
        let lines = markdown.split(separator: "\n").map(String.init)
        return lines.indices.compactMap { index in
            let line = lines[index]
            if line.hasPrefix("#") { return .heading(line.trimmingCharacters(in: ["#", " "])) }
            guard line.hasPrefix("|") else { return .words(styled(line)) }
            // The names of the columns, and the rule under them.
            if line.hasPrefix("|--") || lines.indices.contains(index + 1) && lines[index + 1].hasPrefix("|--") { return nil }
            let cells = line.components(separatedBy: " | ").map { $0.trimmingCharacters(in: ["|", " "]) }
            guard cells.count >= 3, let licence = cells.last else { return .words(styled(line)) }
            return .code(source: styled(cells[1..<cells.count - 1].joined(separator: " | ")), licence: styled(licence))
        }
    }

    private static func styled(_ words: String) -> AttributedString {
        (try? AttributedString(markdown: words, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(words)
    }
}

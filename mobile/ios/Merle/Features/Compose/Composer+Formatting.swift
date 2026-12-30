import SwiftUI

extension Composer {
    /// How the chosen text looks, or the text typed next.
    struct Looks: Equatable {
        var bold = false
        var italic = false
        var list = false
        var link: URL?
    }

    var looks: Looks {
        let next = selection.typingAttributes(in: body)
        let font = next.font.look
        let place = place
        return Looks(
            bold: font.bold,
            italic: font.italic,
            list: isList(text: String(body.characters), start: place.lowerBound, end: place.upperBound),
            link: next.link
        )
    }

    func toggleBold() { let on = !looks.bold; restyle { $0.bold = on } }
    func toggleItalic() { let on = !looks.italic; restyle { $0.italic = on } }

    private func restyle(_ change: (inout FontLook) -> Void) {
        body.transformAttributes(in: &selection) { attributes in
            var look = attributes.font.look
            change(&look)
            attributes.font = look.font
        }
    }

    func toggleList() {
        let place = place
        apply(Merle.toggleList(text: String(body.characters), start: place.lowerBound, end: place.upperBound))
    }

    /// Goes on with a list, or ends it, when Return is what made `old` the text there is now.
    func continueList(from old: AttributedString) {
        guard case .insertionPoint(let cursor) = selection.indices(in: body), cursor > body.startIndex,
            body.characters[body.characters.index(before: cursor)] == "\n",
            body.utf16.count == old.utf16.count + 1,
            let edit = afterReturn(text: String(body.characters), at: place.lowerBound)
        else { return }
        apply([edit])
    }

    /// Links the chosen text to `address`, or writes `words` there as the link when none is chosen.
    func link(to address: String, words: String) {
        guard let url = URL(string: address) else { return }
        if case .insertionPoint(let cursor) = selection.indices(in: body) {
            if let link = linked(at: cursor) {
                body[link].link = url
            } else {
                var next = selection.typingAttributes(in: body)
                var link = AttributedString(words, attributes: next)
                link.link = url
                body.replaceSelection(&selection, with: link)
                // What is typed after the link isn't part of it.
                next.link = nil
                if case .insertionPoint(let end) = selection.indices(in: body) {
                    selection = AttributedTextSelection(insertionPoint: end, typingAttributes: next)
                }
            }
        } else {
            body.transformAttributes(in: &selection) { $0.link = url }
        }
    }

    func unlink() {
        if case .insertionPoint(let cursor) = selection.indices(in: body) {
            if let link = linked(at: cursor) { body[link].link = nil }
        } else {
            body.transformAttributes(in: &selection) { $0.link = nil }
        }
    }

    /// The link the cursor is in or behind.
    private func linked(at cursor: AttributedString.Index) -> Range<AttributedString.Index>? {
        body.runs[\.link].first { $0.0 != nil && $0.1.lowerBound <= cursor && cursor <= $0.1.upperBound }?.1
    }

    /// What is chosen, from its first to its last place, in UTF-16 units as Rust counts.
    private var place: ClosedRange<UInt32> {
        let offset = { (index: AttributedString.Index) in
            UInt32(self.body.utf16.distance(from: self.body.startIndex, to: index))
        }
        switch selection.indices(in: body) {
        case .insertionPoint(let cursor): return offset(cursor)...offset(cursor)
        case .ranges(let ranges):
            guard let first = ranges.ranges.first, let last = ranges.ranges.last else { return 0...0 }
            return offset(first.lowerBound)...offset(last.upperBound)
        }
    }

    /// Makes `edits`, the last one first, and keeps the cursor or what is chosen where it was in the text.
    private func apply(_ edits: [TextEdit]) {
        var (start, end) = (Int(place.lowerBound), Int(place.upperBound))
        var text = body
        for edit in edits {
            let from = text.utf16.index(text.startIndex, offsetBy: Int(edit.start))
            let to = text.utf16.index(text.startIndex, offsetBy: Int(edit.end))
            text.characters.replaceSubrange(from..<to, with: edit.text)
            let longer = edit.text.utf16.count - Int(edit.end - edit.start)
            if edit.start <= start { start = max(Int(edit.start), start + longer) }
            if edit.start <= end { end = max(Int(edit.start), end + longer) }
        }
        body = text
        let place = { text.utf16.index(text.startIndex, offsetBy: $0) }
        selection = start == end
            ? AttributedTextSelection(insertionPoint: place(end)) : AttributedTextSelection(range: place(start)..<place(end))
    }
}

import SwiftUI

extension RichText {
    init(_ text: AttributedString) {
        var marks: [Mark] = []
        var end: UInt32 = 0
        for run in text.runs {
            let start = end
            end += UInt32(text[run.range].utf16.count)
            let font = run.font.look
            let looks = [
                run.link.map { Look.link(address: $0.absoluteString) }, font.bold ? .bold : nil, font.italic ? .italic : nil,
            ]
            for look in looks.compactMap(\.self) {
                if let before = marks.firstIndex(where: { $0.end == start && $0.look == look }) {
                    marks[before].end = end
                } else {
                    marks.append(Mark(start: start, end: end, look: look))
                }
            }
        }
        self.init(text: String(text.characters), marks: marks)
    }
}

extension AttributedString {
    init(_ rich: RichText) {
        self.init(rich.text)
        for mark in rich.marks {
            let start = utf16.index(startIndex, offsetBy: Int(mark.start))
            let range = start..<utf16.index(start, offsetBy: Int(mark.end - mark.start))
            if case .link(let address) = mark.look {
                self[range].link = URL(string: address)
                continue
            }
            for run in self[range].runs {
                var look = run.font.look
                if mark.look == .bold { look.bold = true } else { look.italic = true }
                self[run.range].font = look.font
            }
        }
    }
}

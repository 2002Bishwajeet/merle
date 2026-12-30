import SwiftUI

/// Bold and italic, the only things about a font that go out with a message.
struct FontLook: Equatable {
    var bold = false
    var italic = false

    var font: Font { .body.bold(bold).italic(italic) }
}

extension Font? {
    var look: FontLook {
        guard let font = self?.resolve(in: EnvironmentValues().fontResolutionContext) else { return FontLook() }
        return FontLook(bold: font.isBold, italic: font.isItalic)
    }
}

import SwiftUI

/// The colours of the look that was chosen, by their names.
@MainActor extension Color {
    static var frame: Color { Theme.shared.colors.frame }
    static var sheet: Color { Theme.shared.colors.sheet }
    static var raised: Color { Theme.shared.colors.raised }
    static var field: Color { Theme.shared.colors.field }
    static var line: Color { Theme.shared.colors.line }
    static var ink: Color { Theme.shared.colors.ink }
    static var mute: Color { Theme.shared.colors.mute }
    static var selected: Color { Theme.shared.colors.selected }
    static var active: Color { Theme.shared.colors.active }
    static var cta: Color { Theme.shared.colors.cta }
    static var ctaInk: Color { Theme.shared.colors.ctaInk }
    static var ok: Color { Theme.shared.colors.ok }
    static var failed: Color { Theme.shared.colors.failed }

    /// The accent as it is in the light: dark enough under a system control's white icon in every look.
    static var swipe: Color {
        let accent = Palette.light(Theme.shared.looks.accent).cta
        return Color(light: accent, dark: accent)
    }
}

extension Color {
    /// Paper and ink of the four avatars, by `Person.tint`.
    static let avatars: [(paper: Color, ink: Color)] = [
        (Color(light: 0xD3E5DC, dark: 0x1F3B31), Color(light: 0x2E5E4E, dark: 0xA6D8C4)),
        (Color(light: 0xF1D9DC, dark: 0x46242C), Color(light: 0x7A1F2B, dark: 0xEFB9C0)),
        (Color(light: 0xDFE6CF, dark: 0x323A20), Color(light: 0x4F552D, dark: 0xD0D7A4)),
        (Color(light: 0xD2E2F3, dark: 0x203A57), Color(light: 0x1B558F, dark: 0xB9D6F5)),
    ]

    init(light: UInt32, dark: UInt32) {
        self.init(uiColor: UIColor { $0.userInterfaceStyle == .dark ? UIColor(hex: dark) : UIColor(hex: light) })
    }
}

private extension UIColor {
    convenience init(hex: UInt32) {
        let channel = { (shift: UInt32) in CGFloat(hex >> shift & 0xFF) / 255 }
        self.init(red: channel(16), green: channel(8), blue: channel(0), alpha: 1)
    }
}

import SwiftUI

/// The desktop app's palette (docs/DESIGN.md), light and dark, by its names.
extension Color {
    /// Behind everything; controls sit on it.
    static let frame = Color(light: 0xF5F7FA, dark: 0x0B0C0E)
    /// What is read: a letter, a bottom sheet.
    static let sheet = Color(light: 0xFFFFFF, dark: 0x131417)
    static let raised = Color(light: 0xFFFFFF, dark: 0x1A1C20)
    static let field = Color(light: 0xEDF1F6, dark: 0x1A1C20)
    static let line = Color(light: 0xE2E7EE, dark: 0x24262B)
    static let ink = Color(light: 0x19202A, dark: 0xECECEE)
    static let mute = Color(light: 0x57616E, dark: 0x9A9CA3)
    static let selected = Color(light: 0xE3ECF6, dark: 0x1A1E25)
    static let active = Color(light: 0xE9EEF4, dark: 0x1B1D21)
    /// Aegean, Merle's only accent.
    static let cta = Color(light: 0x1F5FA6, dark: 0x9CC3EE)
    static let ctaInk = Color(light: 0xFFFFFF, dark: 0x0B1726)
    static let ok = Color(light: 0x2E5E4E, dark: 0x6FB39A)
    static let failed = Color(light: 0xA8202A, dark: 0xF2A7A7)
    /// Dark enough under a system control's white icon in both themes.
    static let swipe = Color(light: 0x1F5FA6, dark: 0x1F5FA6)

    /// Paper and ink of the four avatars, by `Person.tint`.
    static let avatars: [(paper: Color, ink: Color)] = [
        (Color(light: 0xD3E5DC, dark: 0x1F3B31), Color(light: 0x2E5E4E, dark: 0xA6D8C4)),
        (Color(light: 0xF1D9DC, dark: 0x46242C), Color(light: 0x7A1F2B, dark: 0xEFB9C0)),
        (Color(light: 0xDFE6CF, dark: 0x323A20), Color(light: 0x4F552D, dark: 0xD0D7A4)),
        (Color(light: 0xD2E2F3, dark: 0x203A57), Color(light: 0x1B558F, dark: 0xB9D6F5)),
    ]

    private init(light: UInt32, dark: UInt32) {
        self.init(uiColor: UIColor { $0.userInterfaceStyle == .dark ? UIColor(hex: dark) : UIColor(hex: light) })
    }
}

private extension UIColor {
    convenience init(hex: UInt32) {
        let channel = { (shift: UInt32) in CGFloat(hex >> shift & 0xFF) / 255 }
        self.init(red: channel(16), green: channel(8), blue: channel(0), alpha: 1)
    }
}

extension TrustTone {
    var color: Color {
        switch self {
        case .good: .ok
        case .unchecked: .mute
        case .failed: .failed
        }
    }

    @MainActor var icon: Icon {
        switch self {
        case .good: Icon("badge-check")
        case .unchecked: Icon("triangle-alert")
        case .failed: Icon("shield-alert")
        }
    }
}

/// Merle's colours (docs/DESIGN.md) by their names: as numbers here, and as what a screen paints with in `Theme`.
struct Palette<Value: Sendable>: Sendable {
    /// Behind everything; controls sit on it.
    var frame: Value
    /// What is read: a letter, a bottom sheet.
    var sheet: Value
    var raised: Value
    var field: Value
    var line: Value
    var ink: Value
    var mute: Value
    var selected: Value
    var active: Value
    /// The accent.
    var cta: Value
    var ctaInk: Value
    var ok: Value
    var failed: Value
}

/// The same as the desktop app's (crates/app/src/theme).
extension Palette where Value == UInt32 {
    static let light = Self(
        frame: 0xF5F7FA, sheet: 0xFFFFFF, raised: 0xFFFFFF, field: 0xEDF1F6, line: 0xE2E7EE, ink: 0x19202A, mute: 0x57616E,
        selected: 0xE3ECF6, active: 0xE9EEF4, cta: 0x1F5FA6, ctaInk: 0xFFFFFF, ok: 0x2E5E4E, failed: 0xA8202A
    )
    static let dark = Self(
        frame: 0x0B0C0E, sheet: 0x131417, raised: 0x1A1C20, field: 0x1A1C20, line: 0x24262B, ink: 0xECECEE, mute: 0x9A9CA3,
        selected: 0x1A1E25, active: 0x1B1D21, cta: 0x9CC3EE, ctaInk: 0x0B1726, ok: 0x6FB39A, failed: 0xF2A7A7
    )
    static let dusk = Self(
        frame: 0x0F1318, sheet: 0x151A21, raised: 0x1B2129, field: 0x1B2129, line: 0x29303A, ink: 0xEFF2F6, mute: 0xA0A8B3,
        selected: 0x1E3350, active: 0x1F252E, cta: 0x8DB8E8, ctaInk: 0x0E1A2B, ok: 0x6FB39A, failed: 0xF2A7A7
    )

    /// An accent changes nothing else: blue is the palette's own.
    static func light(_ accent: Accent) -> Self { light.with(accent, green: 0x15803D, orange: 0xC2410C) }
    static func dark(_ accent: Accent, isDusk: Bool = false) -> Self {
        (isDusk ? dusk : dark).with(accent, green: 0x4ADE80, orange: 0xFB923C)
    }

    private func with(_ accent: Accent, green: Value, orange: Value) -> Self {
        var palette = self
        switch accent {
        case .blue: break
        case .green: palette.cta = green
        case .orange: palette.cta = orange
        }
        return palette
    }
}

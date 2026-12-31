import Observation
import SwiftUI

/// How Merle looks. The store has the truth, and the preferences a copy, which is there before the first frame.
@MainActor @Observable
final class Theme {
    static let shared = Theme(kept: .ofThisPhone)

    private(set) var looks: Looks
    private(set) var colors: Palette<Color>
    private let kept: UserDefaults

    init(kept: UserDefaults) {
        self.kept = kept
        let looks = Looks(kept: kept.dictionary(forKey: "looks") as? [String: String] ?? [:])
        self.looks = looks
        colors = Palette(looks)
    }

    /// Dusk is a dark of its own.
    var scheme: ColorScheme? {
        switch looks.appearance {
        case .system: nil
        case .light: .light
        case .dark, .dusk: .dark
        }
    }

    func show(_ looks: Looks) {
        guard looks != self.looks else { return }
        self.looks = looks
        colors = Palette(looks)
        kept.set(looks.names, forKey: "looks")
    }
}

extension Palette where Value == Color {
    init(_ looks: Looks) {
        let (light, dark) = (Palette<UInt32>.light(looks.accent), Palette<UInt32>.dark(looks.accent, isDusk: looks.appearance == .dusk))
        let color = { (role: KeyPath<Palette<UInt32>, UInt32>) in Color(light: light[keyPath: role], dark: dark[keyPath: role]) }
        self.init(
            frame: color(\.frame), sheet: color(\.sheet), raised: color(\.raised), field: color(\.field), line: color(\.line),
            ink: color(\.ink), mute: color(\.mute), selected: color(\.selected), active: color(\.active), cta: color(\.cta),
            ctaInk: color(\.ctaInk), ok: color(\.ok), failed: color(\.failed)
        )
    }
}

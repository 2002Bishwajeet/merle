extension Appearance: CaseIterable {
    public static let allCases: [Appearance] = [.system, .light, .dark, .dusk]
}

extension Accent: CaseIterable {
    public static let allCases: [Accent] = [.blue, .green, .orange]
}

extension Density: CaseIterable {
    public static let allCases: [Density] = [.comfortable, .compact]
}

/// As the preferences keep them: each choice by its name, and what isn't known as Merle comes.
extension Looks {
    var names: [String: String] { ["appearance": "\(appearance)", "accent": "\(accent)", "density": "\(density)"] }

    init(kept names: [String: String]) {
        self.init(
            appearance: Self.named(names["appearance"]) ?? .system,
            accent: Self.named(names["accent"]) ?? .blue,
            density: Self.named(names["density"]) ?? .comfortable
        )
    }

    private static func named<Choice: CaseIterable>(_ name: String?) -> Choice? { Choice.allCases.first { "\($0)" == name } }
}

extension Session {
    /// Shows `looks` at once, on every screen, and keeps them.
    func choose(_ looks: Looks) async {
        guard let mail = list?.mail else { return }
        theme.show(looks)
        do {
            try await mail.settings {
                try $0.setAppearance(appearance: looks.appearance)
                try $0.setAccent(accent: looks.accent)
                try $0.setDensity(density: looks.density)
            }
        } catch {
            toast = Toast(text: error.words)
            // They are as the store has them again when the app next starts, so they are now.
            if let kept = try? await mail.settings({ try $0.looks() }) { theme.show(kept) }
        }
    }
}

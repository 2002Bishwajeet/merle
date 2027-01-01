import SwiftUI

/// How Merle looks. A choice shows at once, here and on every other screen.
struct AppearanceView: View {
    let session: Session
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var textSize

    private var looks: Looks { Theme.shared.looks }

    var body: some View {
        CardPage(title: String(localized: "Appearance")) {
            LazyVGrid(columns: Array(repeating: GridItem(spacing: 12, alignment: .top), count: textSize.isAccessibilitySize ? 1 : 2), spacing: 16) {
                ForEach(Appearance.allCases, id: \.self) { appearance in
                    ThemeTile(appearance: appearance, accent: looks.accent, isChosen: looks.appearance == appearance) {
                        choose { $0.appearance = appearance }
                    }
                }
            }
            .padding(.top, 16)
            CardHeading("Colour")
            AdaptiveStack(alignment: .center) {
                ForEach(Accent.allCases, id: \.self) { accent in
                    AccentButton(accent: accent, isChosen: looks.accent == accent) { choose { $0.accent = accent } }
                }
            }
            CardHeading("Rows")
            RadioRow(title: "Comfortable", note: "Two lines and a photo", isChosen: looks.density == .comfortable) {
                choose { $0.density = .comfortable }
            }
            RadioRow(title: "Compact", note: "More messages at once", isChosen: looks.density == .compact) {
                choose { $0.density = .compact }
            }
            CardHeading("Text size")
            Text("Merle follows this iPhone's text size.").font(.subheadline).foregroundStyle(Color.mute)
            OutlinedButton(title: "Open Settings", icon: .externalLink) {
                if let settings = URL(string: UIApplication.openSettingsURLString) { openURL(settings) }
            }
            .padding(.top, 12)
        }
    }

    private func choose(_ change: (inout Looks) -> Void) {
        var looks = looks
        change(&looks)
        Task { await session.choose(looks) }
    }
}

import SwiftUI

/// A look in its own colours: a page with a few lines and a button. That of the system is half light, half dark.
struct ThemeTile: View {
    let appearance: Appearance
    let accent: Accent
    let isChosen: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            VStack(alignment: .leading, spacing: 8) {
                picture
                    .frame(height: 76)
                    .clipShape(.rect(cornerRadius: 12))
                    .overlay {
                        RoundedRectangle(cornerRadius: 12).strokeBorder(isChosen ? Color.cta : .line, lineWidth: isChosen ? 2 : 1)
                    }
                Text(appearance.title).font(.subheadline.weight(isChosen ? .semibold : .regular))
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(appearance.title)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }

    @ViewBuilder private var picture: some View {
        switch appearance {
        case .system: page(.light(accent)).overlay { page(.dark(accent)).mask { Half() } }
        case .light: page(.light(accent))
        case .dark: page(.dark(accent))
        case .dusk: page(.dark(accent, isDusk: true))
        }
    }

    private func page(_ palette: Palette<UInt32>) -> some View {
        let color = { (role: KeyPath<Palette<UInt32>, UInt32>) in Color(light: palette[keyPath: role], dark: palette[keyPath: role]) }
        return color(\.frame).overlay {
            VStack(alignment: .leading, spacing: 7) {
                Capsule().fill(color(\.ink)).opacity(0.85).frame(width: 60, height: 5)
                Capsule().fill(color(\.ink)).opacity(0.35).frame(width: 96, height: 5)
                RoundedRectangle(cornerRadius: 4).fill(color(\.cta)).frame(width: 28, height: 9)
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(color(\.sheet), in: .rect(cornerRadius: 8))
            .padding(EdgeInsets(top: 14, leading: 14, bottom: -8, trailing: 14))
        }
    }
}

/// The right side of a tile, cut at a slant.
private struct Half: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.addLines([
                CGPoint(x: rect.width * 0.58, y: 0), CGPoint(x: rect.width, y: 0), CGPoint(x: rect.width, y: rect.height),
                CGPoint(x: rect.width * 0.42, y: rect.height),
            ])
        }
    }
}

import SwiftUI

struct AccentButton: View {
    let accent: Accent
    let isChosen: Bool
    let choose: () -> Void

    var body: some View {
        let color = Color(light: Palette.light(accent).cta, dark: Palette.dark(accent, isDusk: Theme.shared.looks.appearance == .dusk).cta)
        Button(action: choose) {
            HStack(spacing: 10) {
                Circle()
                    .fill(color)
                    .frame(width: 24, height: 24)
                    .padding(4)
                    .overlay { if isChosen { Circle().strokeBorder(color, lineWidth: 2) } }
                Text(accent.title).font(.subheadline.weight(isChosen ? .semibold : .regular))
            }
            .padding(.trailing, 8)
            .frame(minHeight: 48)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

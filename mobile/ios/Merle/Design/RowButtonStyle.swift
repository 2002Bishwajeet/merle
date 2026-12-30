import SwiftUI

/// A row that answers a press with its background.
struct RowButtonStyle: ButtonStyle {
    var background = Color.clear

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Color.active : background, in: .rect(cornerRadius: 12))
            .contentShape(.rect)
    }
}

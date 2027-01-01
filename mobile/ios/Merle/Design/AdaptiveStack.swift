import SwiftUI

/// Side by side, or one above the other at the text sizes for accessibility.
struct AdaptiveStack<Content: View>: View {
    var alignment = VerticalAlignment.top
    var spacing: CGFloat = 12
    /// Between one above the other; nil for the system's own.
    var largeSpacing: CGFloat? = 16
    @ViewBuilder let content: Content
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: largeSpacing)) : AnyLayout(HStackLayout(alignment: alignment, spacing: spacing))
        layout { content }
    }
}

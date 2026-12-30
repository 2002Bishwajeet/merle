import SwiftUI

/// Side by side, or one above the other at the text sizes for accessibility.
struct AdaptiveStack<Content: View>: View {
    var alignment = VerticalAlignment.top
    @ViewBuilder let content: Content
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 16)) : AnyLayout(HStackLayout(alignment: alignment, spacing: 12))
        layout { content }
    }
}

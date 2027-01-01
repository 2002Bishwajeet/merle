import SwiftUI

/// The icon before a row's title, below the avatars of the rows above. The largest text has all the width.
struct RowIcon: View {
    let icon: ImageResource
    @ScaledMetric private var width = 40.0
    @Environment(\.dynamicTypeSize) private var textSize

    init(_ icon: ImageResource) { self.icon = icon }

    var body: some View {
        if !textSize.isAccessibilitySize { Icon(icon).frame(minWidth: width) }
    }
}

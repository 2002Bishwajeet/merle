import SwiftUI

extension View {
    /// Words that say what the rows below them have in common.
    func sectionHeading() -> some View {
        font(.footnote.weight(.medium)).foregroundStyle(Color.mute).accessibilityAddTraits(.isHeader)
    }
}

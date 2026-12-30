import SwiftUI

/// One of Merle's icons (mobile/icons.py), which grows with the text beside it. It says nothing to VoiceOver:
/// the control it is in does.
struct Icon: View {
    private let image: ImageResource
    @ScaledMetric private var size: CGFloat

    init(_ image: ImageResource, size: CGFloat = 22) {
        self.image = image
        _size = ScaledMetric(wrappedValue: size, relativeTo: .body)
    }

    var body: some View {
        Image(image).resizable().frame(width: size, height: size).accessibilityHidden(true)
    }
}

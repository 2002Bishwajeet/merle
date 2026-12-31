import SwiftUI

extension View {
    /// A thin line around it, which lets every tap through.
    func outlined(_ radius: CGFloat = 12) -> some View {
        overlay { RoundedRectangle(cornerRadius: radius).strokeBorder(Color.line).allowsHitTesting(false) }
    }
}

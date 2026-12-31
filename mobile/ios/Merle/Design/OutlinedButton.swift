import SwiftUI

/// Something else to do, as wide as the screen lets it.
struct OutlinedButton: View {
    let title: LocalizedStringKey
    let icon: ImageResource
    /// What it is doing, while that takes time.
    var busy: LocalizedStringKey?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if busy == nil { Icon(icon, size: 18) } else { ProgressView() }
                Text(busy ?? title).font(.subheadline.weight(.medium)).multilineTextAlignment(.leading)
            }
            .padding(EdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12))
            .frame(maxWidth: .infinity, minHeight: 44)
            .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.line) }
        }
        .buttonStyle(RowButtonStyle())
        .allowsHitTesting(busy == nil)
    }
}

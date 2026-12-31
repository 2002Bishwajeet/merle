import SwiftUI

/// Something to do or a place to choose, in a sheet.
struct SheetRow: View {
    let title: String
    let icon: ImageResource
    /// What is true of it already.
    var note: LocalizedStringKey?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 16) {
                Icon(icon)
                AdaptiveStack(alignment: .center) {
                    Text(title).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                    if let note {
                        HStack(spacing: 16) {
                            Icon(.check, size: 16)
                            Text(note).font(.subheadline)
                        }
                    }
                }
            }
            .padding(EdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12))
            .frame(minHeight: 48)
        }
        .buttonStyle(RowButtonStyle())
        .padding(.horizontal, -12)
    }
}

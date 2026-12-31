import SwiftUI

/// Something to do or a place to choose, in a sheet.
struct SheetRow: View {
    let title: String
    let icon: ImageResource
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 16) {
                Icon(icon)
                Text(title).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(EdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12))
            .frame(minHeight: 48)
        }
        .buttonStyle(RowButtonStyle())
        .padding(.horizontal, -12)
    }
}

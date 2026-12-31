import SwiftUI

/// The server refused the password, and the way to give it another.
struct RefusedNotice: View {
    let words: String
    let update: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Icon(.keyRound, size: 18).foregroundStyle(Color.failed)
            VStack(alignment: .leading, spacing: 10) {
                Text(words).font(.subheadline)
                Button(action: update) {
                    Text("Update password")
                        .font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .frame(minHeight: 44)
                }
                .buttonStyle(RowButtonStyle(background: .sheet))
                .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.line).allowsHitTesting(false) }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.field, in: .rect(cornerRadius: 12))
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }
}

import SwiftUI

/// Something above the list that stays until it is put right, and how.
struct Notice: View {
    let words: String
    var action: LocalizedStringKey?
    var act: () -> Void = {}

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Icon(.triangleAlert, size: 18)
            VStack(alignment: .leading, spacing: 0) {
                Text(words).font(.subheadline)
                if let action {
                    Button(action: act) {
                        Text(action)
                            .font(.subheadline.bold())
                            .foregroundStyle(Color.cta)
                            .frame(minHeight: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.borderless)
                }
            }
        }
        .foregroundStyle(Color.mute)
        .padding(.horizontal, 24)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

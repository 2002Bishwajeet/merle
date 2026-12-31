import SwiftUI

struct MailboxRow: View {
    let title: String
    let icon: ImageResource
    let count: Int
    let spokenCount: LocalizedStringKey
    let isSelected: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(spacing: 16) {
                Icon(icon).foregroundStyle(isSelected ? Color.cta : Color.mute)
                Text(title).fontWeight(isSelected ? .semibold : .regular)
                Spacer(minLength: 8)
                if count > 0 {
                    Text(count, format: .number)
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(isSelected ? Color.ink : Color.mute)
                        .accessibilityLabel(spokenCount)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minHeight: 48)
        }
        .buttonStyle(RowButtonStyle(background: isSelected ? .selected : .clear))
        .padding(.horizontal, -12)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

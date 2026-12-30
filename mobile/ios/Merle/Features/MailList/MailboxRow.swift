import SwiftUI

struct MailboxRow: View {
    let folder: Folder
    let isSelected: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(spacing: 16) {
                Icon(folder.icon).foregroundStyle(isSelected ? Color.cta : Color.mute)
                Text(folder.title).fontWeight(isSelected ? .semibold : .regular)
                Spacer(minLength: 8)
                if folder.unread > 0 {
                    Text(folder.unread, format: .number)
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(isSelected ? Color.ink : Color.mute)
                        .accessibilityLabel("\(folder.unread) unread")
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

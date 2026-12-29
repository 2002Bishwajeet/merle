import SwiftUI

struct MailboxesView: View {
    let list: MailList
    @Environment(\.dismiss) private var dismiss

    private static let order: [FolderRole] = [.inbox, .sent, .drafts, .archive, .junk, .trash, .other]

    /// The desktop's order; the user's own folders come last, as the store has them.
    private var folders: [Folder] {
        Self.order.flatMap { role in list.folders.filter { $0.role == role } }
    }

    var body: some View {
        BottomSheet(title: "Mailboxes") {
            ForEach(folders, id: \.id) { folder in
                let isSelected = folder.id == list.folder?.id
                Button {
                    dismiss()
                    Task { await list.choose(folder) }
                } label: {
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
    }
}

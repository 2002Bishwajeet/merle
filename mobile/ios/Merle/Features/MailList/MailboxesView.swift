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
                MailboxRow(folder: folder, isSelected: folder.id == list.folder?.id) {
                    dismiss()
                    Task { await list.choose(folder) }
                }
            }
        }
    }
}

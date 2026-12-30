import SwiftUI

struct MailboxesView: View {
    let list: MailList
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: "Mailboxes") {
            ForEach(list.folders, id: \.id) { folder in
                MailboxRow(folder: folder, isSelected: folder.id == list.folder?.id) {
                    dismiss()
                    Task { await list.choose(folder) }
                }
            }
        }
    }
}

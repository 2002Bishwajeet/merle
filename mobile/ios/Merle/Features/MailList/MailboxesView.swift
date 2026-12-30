import SwiftUI

struct MailboxesView: View {
    let list: MailList
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: "Mailboxes") {
            ForEach(list.folders, id: \.id) { folder in
                MailboxRow(
                    title: folder.title, icon: folder.icon, count: Int(clamping: folder.unread), spokenCount: "\(folder.unread) unread",
                    isSelected: !list.isScheduledOpen && folder.id == list.folder?.id
                ) {
                    dismiss()
                    Task { await list.choose(folder) }
                }
                if folder.role == .inbox, !list.scheduled.isEmpty || list.isScheduledOpen { scheduled }
            }
        }
    }

    private var scheduled: some View {
        MailboxRow(
            title: String(localized: "Scheduled"), icon: .calendarClock, count: list.scheduled.count,
            spokenCount: "\(list.scheduled.count) waiting", isSelected: list.isScheduledOpen
        ) {
            dismiss()
            Task { await list.openScheduled() }
        }
    }
}

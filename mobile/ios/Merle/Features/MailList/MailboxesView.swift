import SwiftUI

/// The mailboxes of the account shown, or of every account: the Inboxes together, then each account's own.
struct MailboxesView: View {
    let list: MailList
    let openTabs: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: "Mailboxes") {
            if list.accounts.count > 1, list.scope == nil {
                let unread = list.unread(of: nil)
                row(String(localized: "Inbox"), .inbox, unread, "\(unread) unread", isSelected: isMail && list.folder == nil) { await list.openInbox(of: nil) }
                waiting
                ForEach(list.accounts) { account in
                    Text(account.person.email)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(Color.mute)
                        .padding(.top, 16)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(folders(of: account.id), id: \.id, content: row)
                }
            } else {
                ForEach(folders(of: list.scope), id: \.id) { folder in
                    row(folder)
                    if folder.role == .inbox { waiting }
                }
            }
            Color.line.frame(height: 1).padding(.vertical, 8)
            MailboxRow(title: String(localized: "Inbox tabs…"), icon: .tag, count: 0, spokenCount: "", isSelected: false) {
                openTabs()
                dismiss()
            }
        }
    }

    private var isMail: Bool { list.place == .mail }

    private func folders(of account: UInt64?) -> [Folder] { list.folders.filter { $0.account == account } }

    private func row(_ folder: Folder) -> some View {
        row(folder.title, folder.icon, folder.unread, "\(folder.unread) unread", isSelected: isMail && folder.id == list.folder?.id) {
            await list.choose(folder)
        }
    }

    /// What isn't in its place until a time, while there is any.
    @ViewBuilder private var waiting: some View {
        let (snoozed, scheduled) = (UInt64(list.snoozed.count), UInt64(list.scheduledCount))
        if snoozed > 0 || list.place == .snoozed {
            row(String(localized: "Snoozed"), .alarmClock, snoozed, "\(snoozed) waiting", isSelected: list.place == .snoozed) { await list.open(.snoozed) }
        }
        if scheduled > 0 || list.place == .scheduled {
            row(String(localized: "Scheduled"), .calendarClock, scheduled, "\(scheduled) waiting", isSelected: list.place == .scheduled) {
                await list.open(.scheduled)
            }
        }
    }

    private func row(
        _ title: String, _ icon: ImageResource, _ count: UInt64, _ spokenCount: LocalizedStringKey, isSelected: Bool,
        choose: @escaping () async -> Void
    ) -> some View {
        MailboxRow(title: title, icon: icon, count: Int(clamping: count), spokenCount: spokenCount, isSelected: isSelected) {
            dismiss()
            Task { await choose() }
        }
    }
}

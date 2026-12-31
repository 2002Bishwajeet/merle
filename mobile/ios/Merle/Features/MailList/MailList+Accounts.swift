import Foundation

/// Whose mail the list shows.
extension MailList {
    /// The account a new message is from: the one shown, or the first of all.
    var account: MailAccount {
        let id = folder?.account ?? scope
        return accounts.first { $0.id == id } ?? accounts[0]
    }

    /// The accounts whose mail is shown.
    var shown: [MailAccount] { accounts.filter { scope == nil || $0.id == scope } }

    /// Whether the mail of every account is shown together.
    var showsAll: Bool { scope == nil && (place != .mail || folder == nil) }

    /// "All accounts", or the address of the one shown; nil while there is only one.
    var whose: String? {
        guard accounts.count > 1 else { return nil }
        return showsAll ? String(localized: "All accounts") : account.person.email
    }

    var isInbox: Bool { place == .mail && (folder == nil || folder?.role == .inbox) }

    /// The Inboxes of `account`, or without one of every account.
    func inboxes(of account: UInt64?) -> [Folder] { folders.filter { $0.role == .inbox && (account == nil || $0.account == account) } }

    func unread(of account: UInt64?) -> UInt64 { inboxes(of: account).reduce(0) { $0 + $1.unread } }

    var title: String {
        if isSelecting { return String(localized: "\(selected.count) selected") }
        return switch place {
        case .mail: folder?.title ?? String(localized: "Inbox")
        case .snoozed: String(localized: "Snoozed")
        case .scheduled: String(localized: "Scheduled")
        }
    }

    /// "14 unread, updated 08:49", "2 waiting".
    var status: String {
        switch place {
        case .mail: folder?.status ?? (isRead ? Folder.status(unread: unread(of: nil), updated: inboxes(of: nil).compactMap(\.updated).min()) : "")
        case .snoozed: waiting(snoozed.count)
        case .scheduled: waiting(scheduledCount)
        }
    }

    /// "All accounts, 14 unread, updated 08:49".
    var statusOfWhose: String {
        guard let whose, place != .scheduled, !status.isEmpty else { return status }
        return String(localized: "\(whose), \(status)")
    }

    private func waiting(_ count: Int) -> String { count == 0 ? "" : String(localized: "\(count) waiting") }
}

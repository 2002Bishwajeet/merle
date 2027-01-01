import SwiftUI

/// Whose mail to show, adding another account, and the settings of all, beside the picture they are behind.
struct AccountsView: View {
    let list: MailList
    let addAccount: () -> Void
    let openSettings: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { rows }.padding(.horizontal, 20).padding(.vertical, 12)
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(idealWidth: 320)
        .foregroundStyle(Color.ink)
        // The largest text has no room beside anything.
        .presentationCompactAdaptation(textSize.isAccessibilitySize ? .sheet : .popover)
    }

    @ViewBuilder private var rows: some View {
        if list.accounts.count > 1 {
            AccountRow(title: String(localized: "All accounts"), line: unread(of: nil), isSelected: list.scope == nil) {
                Icon(.inbox).foregroundStyle(Color.cta)
            } choose: {
                choose(nil)
            }
        }
        ForEach(list.accounts) { account in
            AccountRow(title: account.person.name, line: line(of: account), isSelected: list.scope == account.id) {
                Avatar(account.person, photo: list.photos[account.id])
            } choose: {
                choose(account.id)
            }
        }
        AccountRow(title: String(localized: "Add account")) {
            Icon(.plus).foregroundStyle(Color.mute)
        } choose: {
            addAccount()
            dismiss()
        }
        AccountRow(title: String(localized: "Settings")) {
            Icon(.settings).foregroundStyle(Color.mute)
        } choose: {
            openSettings()
            dismiss()
        }
    }

    private func unread(of account: UInt64?) -> String {
        let unread = list.unread(of: account)
        return unread == 0 ? String(localized: "All read") : String(localized: "\(unread) unread")
    }

    /// The address, unless it is the name already.
    private func line(of account: MailAccount) -> String {
        let (person, unread) = (account.person, list.unread(of: account.id))
        guard person.name != person.email else { return self.unread(of: account.id) }
        return unread == 0 ? String(localized: "\(person.email)\nAll read") : String(localized: "\(person.email)\n\(unread) unread")
    }

    private func choose(_ account: UInt64?) {
        dismiss()
        Task { await list.openInbox(of: account) }
    }
}

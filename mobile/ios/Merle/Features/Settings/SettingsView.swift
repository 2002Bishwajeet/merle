import SwiftUI

/// The accounts, and what holds for all of them.
struct SettingsView: View {
    let list: MailList
    let session: Session
    let open: (SettingsPage) -> Void
    @State private var undoSeconds: UInt32 = 10

    var body: some View {
        CardPage(title: String(localized: "Settings")) {
            VStack(spacing: 0) {
                ForEach(list.accounts) { account in
                    let isNamed = account.person.name != account.person.email
                    AccountRow(title: account.person.name, line: isNamed ? account.person.email : nil, leadsOn: true) {
                        Avatar(account.person, photo: list.photos[account.id])
                    } choose: {
                        open(.account(account.id))
                    }
                }
                AccountRow(title: String(localized: "Add account")) {
                    Icon(.plus).foregroundStyle(Color.mute)
                } choose: {
                    session.addAccount()
                }
            }
            .padding(.top, 12)
            Color.line.frame(height: 1).padding(.vertical, 8)
            row("Appearance", .palette, value: Theme.shared.looks.appearance.title, .appearance)
            row("Inbox", .inbox, .inbox)
            row("Notifications", .bell, .notifications)
            ChoiceRow(
                icon: .clock, title: "Undo send", note: "How long Merle waits before a message leaves.",
                choices: Array(Set([5, 10, 15, 20, 25, 30, undoSeconds])).sorted(), name: { String(localized: "\($0) s") },
                choice: Binding { undoSeconds } set: { seconds in
                    undoSeconds = seconds
                    Task { await attempt { try await list.mail.settings { try $0.setUndoSeconds(seconds: seconds) } } }
                }
            )
            row("About", .info, .about)
        }
        .task { await attempt { undoSeconds = try await list.mail.settings { try $0.undoSeconds() } } }
    }

    private func row(_ title: LocalizedStringKey, _ icon: ImageResource, value: String? = nil, _ page: SettingsPage) -> some View {
        Button { open(page) } label: { CardRow(icon: icon, title: title, value: value) }.buttonStyle(.plain)
    }

    private func attempt(_ work: () async throws -> Void) async {
        do { try await work() } catch { session.toast = Toast(text: error.words) }
    }
}

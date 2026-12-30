import SwiftUI

/// The mailboxes and the account above the list; below it, search and Compose under the thumb.
struct MailListToolbar: ToolbarContent {
    static let mailboxes = "mailboxes"

    let list: MailList
    let zoom: Namespace.ID
    let chooseMailbox: () -> Void

    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button("Mailboxes", image: .folders, action: chooseMailbox)
        }
        .matchedTransitionSource(id: Self.mailboxes, in: zoom)
        if let account = list.account {
            ToolbarItem(placement: .topBarTrailing) { Avatar(account.person, size: 36) }
                .sharedBackgroundVisibility(.hidden)
        }
        ToolbarItem(placement: .bottomBar) {
            Button { list.notBuilt("Search") } label: {
                HStack(spacing: 8) {
                    Icon(.search, size: 20)
                    Text("Search mail")
                }
                .foregroundStyle(Color.mute)
                .padding(.horizontal, 8)
            }
        }
        ToolbarSpacer(.flexible, placement: .bottomBar)
        ToolbarItem(placement: .bottomBar) {
            Button { list.notBuilt("Compose") } label: {
                Label("Compose", image: .squarePen).foregroundStyle(Color.ctaInk)
            }
            .buttonStyle(.glassProminent)
        }
    }
}

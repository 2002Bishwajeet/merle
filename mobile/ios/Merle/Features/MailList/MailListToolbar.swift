import SwiftUI

/// The mailboxes and the account above the list; below it, the system's search field and Compose under the thumb.
struct MailListToolbar: ToolbarContent {
    static let mailboxes = "mailboxes"

    let list: MailList
    let zoom: Namespace.ID
    let chooseMailbox: () -> Void
    let compose: () -> Void

    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button("Mailboxes", image: .folders, action: chooseMailbox)
        }
        .matchedTransitionSource(id: Self.mailboxes, in: zoom)
        ToolbarItem(placement: .topBarTrailing) { Avatar(list.account.person, size: 36) }
            .sharedBackgroundVisibility(.hidden)
        DefaultToolbarItem(kind: .search, placement: .bottomBar)
        ToolbarSpacer(.fixed, placement: .bottomBar)
        ToolbarItem(placement: .bottomBar) {
            Button(action: compose) {
                Label("Compose", image: .squarePen).foregroundStyle(Color.ctaInk)
            }
            .buttonStyle(.glassProminent)
        }
    }
}

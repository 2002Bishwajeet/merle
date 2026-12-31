import SwiftUI

/// The mailboxes and the accounts above the list; below it, the system's search field and Compose under the thumb.
/// While conversations are selected, the way out, all of them, and what the bar below has no room for.
struct MailListToolbar: ToolbarContent {
    static let mailboxes = "mailboxes"
    static let accounts = "accounts"

    let list: MailList
    let zoom: Namespace.ID
    let chooseMailbox: () -> Void
    let chooseAccount: () -> Void
    let compose: () -> Void

    var body: some ToolbarContent {
        if list.isSelecting { selecting } else { usual }
    }

    @ToolbarContentBuilder private var usual: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button("Mailboxes", image: .folders, action: chooseMailbox)
        }
        .matchedTransitionSource(id: Self.mailboxes, in: zoom)
        ToolbarItem(placement: .topBarTrailing) {
            Button(action: chooseAccount) {
                if list.showsAll { Icon(.users) } else { Avatar(list.account.person, photo: list.photos[list.account.id], size: 36) }
            }
            .buttonStyle(.plain)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(.rect)
            .accessibilityLabel("Accounts")
            .accessibilityValue(list.whose ?? list.account.person.email)
        }
        .sharedBackgroundVisibility(.hidden)
        .matchedTransitionSource(id: Self.accounts, in: zoom)
        DefaultToolbarItem(kind: .search, placement: .bottomBar)
        ToolbarSpacer(.fixed, placement: .bottomBar)
        ToolbarItem(placement: .bottomBar) {
            Button(action: compose) {
                Label("Compose", image: .squarePen).foregroundStyle(Color.ctaInk)
            }
            .buttonStyle(.glassProminent)
        }
    }

    @ToolbarContentBuilder private var selecting: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button("Stop selecting", image: .close, action: list.stopSelecting).disabled(list.isActing)
        }
        ToolbarItemGroup(placement: .topBarTrailing) {
            Button("All", action: list.selectAll).accessibilityLabel("Select all").disabled(list.isActing)
            Menu("More", image: .ellipsis) {
                ForEach(list.more, id: \.title) { more in
                    Button(more.title, image: more.icon) { Task { await list.act(more.action, on: Array(list.selected)) } }
                }
            }
            .disabled(list.isActing)
        }
    }
}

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
                if list.showsAll { Icon(.users) } else { Avatar(list.account.person, size: 36) }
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
            Button("Stop selecting", image: .close, action: list.stopSelecting)
        }
        ToolbarItemGroup(placement: .topBarTrailing) {
            Button("All", action: list.selectAll).accessibilityLabel("Select all")
            Menu("More", image: .ellipsis) {
                let chosen = list.selected
                Button(list.title(of: .star, for: chosen), image: list.areStarred(chosen) ? .starFill : .star) { list.perform(.star, on: Array(chosen)) }
                if list.canJunk(chosen) { Button("Junk", image: .octagonAlert) { Task { await list.act(.junk, on: Array(chosen)) } } }
                if list.canUnjunk(chosen) { Button("Not junk", image: .inbox) { Task { await list.act(.notJunk, on: Array(chosen)) } } }
            }
        }
    }
}

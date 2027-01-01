import SwiftUI

/// The accounts above the list; below it, the system's search field and Compose under the thumb.
/// While conversations are selected, the way out, all of them, and what the bar below has no room for.
struct MailListToolbar<Accounts: View>: ToolbarContent {
    let list: MailList
    @Binding var choosesAccount: Bool
    let compose: () -> Void
    @ViewBuilder let accounts: () -> Accounts

    var body: some ToolbarContent {
        if list.isSelecting { selecting } else { usual }
    }

    @ToolbarContentBuilder private var usual: some ToolbarContent {
        ToolbarItem(placement: .topBarTrailing) {
            Button { choosesAccount = true } label: {
                if list.showsAll { Icon(.users) } else { Avatar(list.account.person, photo: list.photos[list.account.id], size: 36) }
            }
            .buttonStyle(.plain)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(.rect)
            .accessibilityLabel("Accounts")
            .accessibilityValue(list.whose ?? list.account.person.email)
            .popover(isPresented: $choosesAccount, content: accounts)
        }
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

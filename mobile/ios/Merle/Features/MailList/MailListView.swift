import SwiftUI

/// A mailbox: its name, the Inbox's tabs, and its conversations by day. The bars are the system's own, which
/// makes them glass and lets the mail run under them.
struct MailListView: View {
    let list: MailList
    let session: Session
    let open: (UInt64) -> Void
    let compose: () -> Void
    /// Opens a draft, with the reason it wasn't sent if it came back.
    let openDraft: (UInt64, String?) -> Void
    @State private var choosesMailbox = false
    @State private var signsInAgain = false
    @Namespace private var zoom

    var body: some View {
        List {
            SyncNotice(link: session.link) { signsInAgain = true }.plainRow()
            ForEach(session.unsent) { message in
                Notice(words: message.reason, action: "Open message") { openDraft(message.id, message.reason) }.plainRow()
            }
            if list.isRead, list.lines.isEmpty, list.draftsHere.isEmpty, let folder = list.folder, session.link == .inStep || folder.updated != nil {
                QuietView(folder: folder, keepsMail: list.folders.contains { $0.role == .archive }).plainRow()
            }
            if !list.draftsHere.isEmpty { DraftsHere(drafts: list.draftsHere) { openDraft($0, nil) }.plainRow() }
            ForEach(list.lines) { MailLineView(line: $0, list: list, open: open).plainRow() }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .refreshable { await session.checkNow() }
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .navigationTitle(list.folder?.title ?? String(localized: "Inbox"))
        .navigationSubtitle(session.link.progress ?? list.folder?.status ?? "")
        .toolbarTitleDisplayMode(.large)
        .toolbar { MailListToolbar(list: list, zoom: zoom, chooseMailbox: { choosesMailbox = true }, compose: compose) }
        // After the title and the toolbar: before them it is placed too low when the inbox follows the sign-in.
        .safeAreaBar(edge: .top, spacing: 0) {
            if list.folder?.role == .inbox, list.tabs.count > 1 {
                TabStrip(tabs: list.tabs, selected: list.tab) { tab in Task { await list.choose(tab) } }
            }
        }
        .sheet(isPresented: $choosesMailbox) {
            MailboxesView(list: list).navigationTransition(.zoom(sourceID: MailListToolbar.mailboxes, in: zoom))
        }
        .sheet(isPresented: $signsInAgain) { SignInAgainView(session: session, email: list.account.person.email) }
    }
}

private extension View {
    func plainRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}

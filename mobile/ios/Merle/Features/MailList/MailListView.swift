import SwiftUI

/// A mailbox: its name, the Inbox's tabs, and its conversations by day, or what a search of the mail finds. The bars
/// are the system's own, which makes them glass and lets the mail run under them.
struct MailListView: View {
    let list: MailList
    let session: Session
    let open: (UInt64) -> Void
    let compose: () -> Void
    let openDraft: (UInt64) -> Void
    let openFound: (FoundEmail) -> Void
    @State private var choosesMailbox = false
    @State private var signsInAgain = false
    @FocusState private var isTyping: Bool
    /// The line on top when the search opened, to come back to.
    @State private var left: MailList.Line.ID?
    @Namespace private var zoom

    var body: some View {
        @Bindable var search = list.search
        Group {
            // Not one over the other: VoiceOver would go on reading the list, hidden or not.
            if search.isOpen {
                SearchView(search: search, isTyping: $isTyping, open: openFound)
            } else {
                ScrollViewReader { scroll in
                    lines.onAppear {
                        // Once: the list also appears again each time an email is closed.
                        if let left { scroll.scrollTo(left, anchor: .top) }
                        left = nil
                    }
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .navigationTitle(list.isScheduledOpen ? String(localized: "Scheduled") : list.folder?.title ?? String(localized: "Inbox"))
        .navigationSubtitle(session.link.progress ?? status)
        .toolbarTitleDisplayMode(.large)
        .toolbar { MailListToolbar(list: list, zoom: zoom, chooseMailbox: { choosesMailbox = true }, compose: compose) }
        .toolbarVisibility(search.isOpen ? .hidden : .automatic, for: .navigationBar)
        .searchable(text: $search.text, isPresented: isSearching, prompt: "Search mail")
        .searchFocused($isTyping)
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
        .onSubmit(of: .search) { Task { await search.submit() } }
        // After the title and the toolbar: before them it is placed too low when the inbox follows the sign-in.
        .safeAreaBar(edge: .top, spacing: 0) {
            if !search.isOpen, !list.isScheduledOpen, list.folder?.role == .inbox, list.tabs.count > 1 {
                TabStrip(tabs: list.tabs, selected: list.tab, name: \.name) { tab in Task { await list.choose(tab) } }
            }
        }
        .sheet(isPresented: $choosesMailbox) {
            MailboxesView(list: list).navigationTransition(.zoom(sourceID: MailListToolbar.mailboxes, in: zoom))
        }
        .sheet(isPresented: $signsInAgain) { SignInAgainView(session: session, email: list.account.person.email) }
    }

    private var status: String {
        guard list.isScheduledOpen else { return list.folder?.status ?? "" }
        return list.scheduled.isEmpty ? "" : String(localized: "\(list.scheduled.count) waiting")
    }

    private var isSearching: Binding<Bool> {
        Binding { list.search.isOpen } set: { isOpen in
            if isOpen, !list.search.isOpen { left = list.top }
            list.search.isOpen = isOpen
        }
    }

    private var lines: some View {
        List {
            SyncNotice(link: session.link) { signsInAgain = true }.plainRow()
            ForEach(session.unsent) { message in
                Notice(words: message.reason, action: "Open message") { openDraft(message.id) }.plainRow()
            }
            if list.isScheduledOpen { ScheduledLines(list: list, session: session, open: openDraft) } else { conversations }
        }
        .refreshable { await session.checkNow() }
    }

    @ViewBuilder private var conversations: some View {
        if list.isRead, list.lines.isEmpty, list.draftsHere.isEmpty, let folder = list.folder, session.link == .inStep || folder.updated != nil {
            QuietView(folder: folder, keepsMail: list.folders.contains { $0.role == .archive }).plainRow()
        }
        if !list.draftsHere.isEmpty { DraftsHere(drafts: list.draftsHere, open: openDraft).plainRow() }
        ForEach(list.lines) { MailLineView(line: $0, list: list, open: open).plainRow() }
    }
}

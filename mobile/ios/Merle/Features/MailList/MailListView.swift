import SwiftUI

/// A mailbox: its name, the Inbox's tabs, and its conversations by day, or what a search of the mail finds. The bars
/// are the system's own, which makes them glass and lets the mail run under them.
struct MailListView: View {
    @Bindable var list: MailList
    let session: Session
    let open: (Chosen) -> Void
    let compose: () -> Void
    let openDraft: (UInt64) -> Void
    let openFound: (FoundEmail) -> Void
    let openTabs: () -> Void
    let openSettings: () -> Void
    @State private var choosesMailbox = false
    @State private var choosesAccount = false
    @State private var signsInAgain: MailAccount?
    /// What was chosen in a sheet waits for it to go: nothing else can be shown until then.
    @State private var next: (() -> Void)?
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
        .navigationTitle(list.title)
        .modifier(MailListStatus(list: list, session: session))
        .toolbarTitleDisplayMode(.large)
        .toolbar {
            MailListToolbar(
                list: list, zoom: zoom, chooseMailbox: { choosesMailbox = true }, chooseAccount: { choosesAccount = true }, compose: compose
            )
        }
        .toolbarVisibility(search.isOpen ? .hidden : .automatic, for: .navigationBar)
        // An iPhone has no room for it in the title's place, so it makes way there for what is done with the selected rows.
        .searchable(
            text: $search.text, isPresented: isSearching, placement: list.isSelecting ? .toolbarPrincipal : .automatic, prompt: "Search mail"
        )
        .searchFocused($isTyping)
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
        .onSubmit(of: .search) { Task { await search.submit() } }
        .safeAreaBar(edge: .bottom) { if list.isSelecting { SelectionBar(list: list) } }
        .sensoryFeedback(.impact, trigger: list.isSelecting) { $1 }
        .onChange(of: list.selected.count) { if list.isSelecting { AccessibilityNotification.Announcement(list.title).post() } }
        .accessibilityAction(.escape) { list.stopSelecting() }
        .sheet(isPresented: $choosesMailbox, onDismiss: goOn) {
            MailboxesView(list: list) { next = openTabs }.navigationTransition(.zoom(sourceID: MailListToolbar.mailboxes, in: zoom))
        }
        .sheet(isPresented: $choosesAccount, onDismiss: goOn) {
            AccountsView(list: list, addAccount: { next = session.addAccount }, openSettings: { next = openSettings })
                .navigationTransition(.zoom(sourceID: MailListToolbar.accounts, in: zoom))
        }
        .sheet(item: $list.asked) { asked in
            if asked.action == .snooze {
                TimeSheet(title: "Snooze until…", action: "Snooze", working: list.toast.flatMap { $0.isWorking ? $0.text : nil }) {
                    try await list.snooze(asked.chosen, until: $0)
                }
            } else {
                MoveView(list: list, chosen: asked.chosen) { action in Task { await list.answer(asked, with: action) } }
            }
        }
        .sheet(item: $signsInAgain) { SignInAgainView(session: session, account: $0) }
    }

    private func goOn() {
        next?()
        next = nil
    }

    private var isSearching: Binding<Bool> {
        Binding { list.search.isOpen } set: { isOpen in
            if isOpen, !list.search.isOpen { left = list.top }
            list.search.isOpen = isOpen
        }
    }

    private var lines: some View {
        List {
            Section {
                MailNotices(list: list, session: session, signInAgain: { signsInAgain = $0 }, openDraft: openDraft)
                switch list.place {
                case .mail: conversations
                case .snoozed: SnoozedLines(list: list, open: open)
                case .scheduled: ScheduledLines(list: list, session: session, open: openDraft)
                }
            } header: {
                // Not a bar of its own below the title: each would move the other as the title grows, and the list shakes.
                if list.isInbox, list.tabs.count > 1 {
                    TabStrip(tabs: list.tabs, selected: list.tab, name: \.name) { tab in Task { await list.choose(tab) } }
                        .listRowInsets(EdgeInsets())
                        .textCase(nil)
                        .background(Color.frame)
                }
            }
        }
        .refreshable { await session.checkNow() }
    }

    @ViewBuilder private var conversations: some View {
        // Without a folder it is every Inbox.
        if list.isRead, list.lines.isEmpty, list.draftsHere.isEmpty, let folder = list.folder ?? list.inboxes(of: nil).first,
            folder.updated != nil || list.shown.allSatisfy({ session.link(of: $0.id) == .inStep })
        {
            QuietView(folder: folder, keepsMail: list.folders.contains { $0.role == .archive }).plainRow()
        }
        if !list.draftsHere.isEmpty { DraftsHere(drafts: list.draftsHere, open: openDraft).disabled(list.isSelecting).plainRow() }
        ForEach(list.lines) { MailLineView(line: $0, list: list, open: open).plainRow() }
    }
}

extension MailAccount: Identifiable {}

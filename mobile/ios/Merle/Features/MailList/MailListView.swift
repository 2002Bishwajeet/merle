import SwiftUI

/// A mailbox: its name, the Inbox's tabs, and its conversations by day. The bars are the system's own, which
/// makes them glass and lets the mail run under them.
struct MailListView: View {
    let list: MailList
    let open: (UInt64) -> Void
    @State private var choosesMailbox = false
    @Namespace private var zoom

    var body: some View {
        content
            .foregroundStyle(Color.ink)
            .background(Color.frame)
            .navigationTitle(list.folder?.title ?? "")
            .navigationSubtitle(list.folder?.status ?? "")
            .toolbarTitleDisplayMode(.large)
            .toolbar {
                if list.phase == .ready {
                    MailListToolbar(list: list, zoom: zoom) { choosesMailbox = true }
                }
            }
            .sheet(isPresented: $choosesMailbox) {
                MailboxesView(list: list).navigationTransition(.zoom(sourceID: MailListToolbar.mailboxes, in: zoom))
            }
    }

    @ViewBuilder private var content: some View {
        switch list.phase {
        case .opening:
            Color.frame.ignoresSafeArea()
        case .failed(let reason):
            ContentUnavailableView("Merle can't open your mail", image: "triangle-alert", description: Text(reason))
        case .ready:
            List {
                if list.lines.isEmpty, let folder = list.folder {
                    QuietView(folder: folder, keepsMail: list.folders.contains { $0.role == .archive }).plainRow()
                }
                ForEach(list.lines) { MailLineView(line: $0, list: list, open: open).plainRow() }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            .safeAreaBar(edge: .top, spacing: 0) {
                if list.folder?.role == .inbox, list.tabs.count > 1 {
                    TabStrip(tabs: list.tabs, selected: list.tab) { tab in Task { await list.choose(tab) } }
                }
            }
            .refreshable { await list.refresh() }
        }
    }
}

private extension View {
    func plainRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}

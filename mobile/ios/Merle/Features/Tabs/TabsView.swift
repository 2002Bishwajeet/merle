import SwiftUI

/// The Inbox's tabs from top to bottom, to be moved, hidden, added and opened.
struct TabsView: View {
    let list: MailList
    let open: (String) -> Void
    @State private var tabs: InboxTabs
    @State private var isAdding = false

    init(list: MailList, open: @escaping (String) -> Void) {
        self.list = list
        self.open = open
        _tabs = State(initialValue: InboxTabs(list: list))
    }

    var body: some View {
        List {
            Group {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Inbox tabs").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    Text("A message goes to the first tab that takes it, from top to bottom. What no tab takes stays in Primary.")
                        .font(.subheadline)
                        .foregroundStyle(Color.mute)
                }
                .listRowSeparator(.hidden)
                ForEach(tabs.all, id: \.id) { tab in
                    TabRow(tab: tab, tabs: tabs) { open(tab.id) }.moveDisabled(tab.isPrimary)
                }
                .onMove { from, to in
                    guard let from = from.first else { return }
                    let tab = tabs.all[from].id
                    Task { await tabs.move(tab, to: to > from ? to - 1 : to) }
                }
                Button { isAdding = true } label: {
                    HStack(spacing: 12) {
                        Icon(.plus, size: 20).foregroundStyle(Color.mute)
                        Text("Add a tab")
                    }
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .listRowSeparator(.hidden)
            }
            .listRowBackground(Color.sheet)
        }
        .listStyle(.insetGrouped)
        .listSectionMargins(.horizontal, 8)
        .contentMargins(.top, 8, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .navigationTitle("Inbox tabs")
        .toolbarTitleDisplayMode(.inline)
        .toolbar(removing: .title)
        .sheet(isPresented: $isAdding) { NameSheet(title: "Add a tab", action: "Add") { open(try await tabs.add($0)) } }
        .task(id: list.reads) { await tabs.load() }
    }
}

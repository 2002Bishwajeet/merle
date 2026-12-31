import SwiftUI

/// Where to move `chosen`: the Inbox's tabs, then the folders.
struct MoveView: View {
    let list: MailList
    let chosen: [Chosen]
    let choose: (ListAction) -> Void
    /// The tab they are under.
    @State private var here: String?

    var body: some View {
        let places = list.movable(from: list.folders(of: chosen))
        BottomSheet(title: "Move to") {
            if !places.tabs.isEmpty {
                heading("Tabs")
                ForEach(places.tabs, id: \.id) { tab in
                    let isHere = tab.id == here
                    SheetRow(title: tab.name, icon: tab.id == "primary" ? .inbox : .tag, note: isHere ? "Here" : nil) { choose(.file(tab: tab.id)) }
                        .disabled(isHere)
                }
                if !places.folders.isEmpty { heading("Folders").padding(.top, 12) }
            }
            ForEach(places.folders, id: \.id) { folder in
                SheetRow(title: folder.title, icon: folder.icon) { choose(.move(to: folder.id)) }
            }
        }
        .task {
            guard !places.tabs.isEmpty else { return }
            here = if let only = chosen.first, chosen.count == 1 { try? await list.mail.tab(of: only) } else { list.tab?.id }
        }
    }

    private func heading(_ title: LocalizedStringKey) -> some View {
        Text(title).font(.footnote.weight(.medium)).foregroundStyle(Color.mute).accessibilityAddTraits(.isHeader)
    }
}

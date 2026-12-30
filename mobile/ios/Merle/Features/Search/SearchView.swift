import SwiftUI

/// Searching, over the list the search was opened from: the last searches until something typed was looked for, then
/// what it found.
struct SearchView: View {
    let search: Search
    @FocusState.Binding var isTyping: Bool
    let open: (FoundEmail) -> Void

    var body: some View {
        Group {
            if let found = search.found {
                FoundList(found: found, search: search) { email in
                    isTyping = false
                    // Once the keyboard goes: it would come back with the screen it left on.
                    Task { open(email) }
                }
                .id(ObjectIdentifier(found))
            } else {
                RecentSearches(search: search) { words in
                    isTyping = false
                    Task { await search.run(words) }
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .scrollDismissesKeyboard(.immediately)
        .foregroundStyle(Color.ink)
        .safeAreaBar(edge: .top, spacing: 0) {
            TabStrip(tabs: [Search.Scope.everywhere, .folder], selected: search.scope, name: name) { search.scope = $0 }
        }
    }

    private func name(_ scope: Search.Scope) -> String {
        switch scope {
        case .everywhere: String(localized: "Every folder")
        case .folder: search.folder?.title ?? String(localized: "Inbox")
        }
    }
}

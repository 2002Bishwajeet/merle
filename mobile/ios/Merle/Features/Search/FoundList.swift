import SwiftUI

/// What a search found: the phone's first, what the servers add below it, and how far they are.
struct FoundList: View {
    let found: Found
    let search: Search
    let open: (FoundEmail) -> Void

    var body: some View {
        List {
            ForEach([search.failure, found.failure].compactMap(\.self), id: \.self) { words in
                FailureLine(words: words).padding(.horizontal, 24).padding(.vertical, 8).plainRow()
            }
            if !found.counts.isEmpty { counts.plainRow() }
            ForEach(found.ids, id: \.self) { id in
                FoundRow(email: found.rows[id], open: open).task(id: found.rows[id] == nil) { await found.show(id) }.plainRow()
            }
            FoundFooter(found: found, search: search).plainRow()
        }
        .onChange(of: found.isSearching) { _, isSearching in
            guard !isSearching else { return }
            let words = (found.ids.isEmpty ? [found.nothing] : found.counts) + found.outcome
            AccessibilityNotification.Announcement(words.joined(separator: " ")).post()
        }
    }

    private var counts: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(found.counts, id: \.self) { Text($0) }
        }
        .font(.subheadline)
        .foregroundStyle(Color.mute)
        .padding(.horizontal, 24)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

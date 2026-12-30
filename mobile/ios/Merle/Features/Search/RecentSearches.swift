import SwiftUI

/// The last searches: a tap runs one again, a swipe removes it.
struct RecentSearches: View {
    let search: Search
    let run: (String) -> Void

    var body: some View {
        List {
            if let failure = search.failure { FailureLine(words: failure).padding(.horizontal, 24).plainRow() }
            if !search.recent.isEmpty {
                heading.plainRow()
                ForEach(search.recent, id: \.self) { words in
                    Button { run(words) } label: { row(words) }
                        .buttonStyle(RowButtonStyle())
                        .padding(.horizontal, 4)
                        .accessibilityHint("Searches for this again")
                        .swipeActions(edge: .trailing) {
                            Button("Remove", image: .close) { Task { await search.forget(words) } }.tint(.swipe)
                        }
                        .plainRow()
                }
            }
        }
    }

    private var heading: some View {
        AdaptiveStack(alignment: .center) {
            Text("Recent")
                .font(.footnote.weight(.medium))
                .foregroundStyle(Color.mute)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            Button { Task { await search.forgetAll() } } label: {
                Text("Clear all").font(.footnote.weight(.semibold)).foregroundStyle(Color.cta).frame(minHeight: 44).contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .accessibilityHint("Removes every recent search")
        }
        .padding(.horizontal, 24)
    }

    private func row(_ words: String) -> some View {
        HStack(spacing: 24) {
            Icon(.clock, size: 20).foregroundStyle(Color.mute)
            Text(words).frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .frame(minHeight: 48)
    }
}

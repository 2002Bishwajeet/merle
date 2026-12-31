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
                FoundRow(id: id, found: found, open: open).plainRow()
            }
            FoundFooter(found: found, search: search).plainRow()
        }
        .onChange(of: found.counts, initial: true) { say(found.counts) }
        .onChange(of: found.isSearching) {
            if !found.isSearching { say((found.ids.isEmpty ? [found.nothing] : []) + found.outcome) }
        }
    }

    /// Has VoiceOver say `words` after what it is saying, such as the letters typed.
    private func say(_ words: [String]) {
        guard !words.isEmpty else { return }
        var announcement = AttributedString(words.joined(separator: " "))
        announcement.accessibilitySpeechAnnouncementPriority = .low
        AccessibilityNotification.Announcement(announcement).post()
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

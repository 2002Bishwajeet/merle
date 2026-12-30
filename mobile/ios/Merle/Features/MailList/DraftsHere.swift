import SwiftUI

/// The drafts the server has no copy of, above those it has.
struct DraftsHere: View {
    let drafts: [DraftSummary]
    let open: (UInt64) -> Void

    var body: some View {
        VStack(spacing: 0) {
            DayHeading(title: String(localized: "Only on this phone"))
            ForEach(drafts, id: \.id) { draft in
                Button { open(draft.id) } label: { ThreadRow(thread: draft.row) }
                    .buttonStyle(RowButtonStyle())
                    .padding(.horizontal, 4)
            }
        }
    }
}

private extension DraftSummary {
    var row: ThreadSummary {
        ThreadSummary(
            id: id, person: person, subject: subject.isEmpty ? nil : subject, date: saved, snippet: snippet, encrypted: encrypted,
            messages: 1, unread: false, starred: false
        )
    }
}

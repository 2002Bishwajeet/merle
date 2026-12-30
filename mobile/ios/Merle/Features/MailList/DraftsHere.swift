import SwiftUI

/// The drafts the server has no copy of, above those it has.
struct DraftsHere: View {
    let drafts: [ThreadSummary]
    let open: (UInt64) -> Void

    var body: some View {
        VStack(spacing: 0) {
            DayHeading(title: String(localized: "Only on this phone"))
            ForEach(drafts, id: \.id) { draft in
                Button { open(draft.id) } label: { ThreadRow(thread: draft) }
                    .buttonStyle(RowButtonStyle())
                    .padding(.horizontal, 4)
            }
        }
    }
}

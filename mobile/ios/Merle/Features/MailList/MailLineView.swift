import SwiftUI

/// A line of the list: the heading of a day, or a conversation that opens and is swiped away to archive it.
struct MailLineView: View {
    let line: MailList.Line
    let list: MailList
    let open: (UInt64) -> Void

    var body: some View {
        // One container a line: a bare `switch` has List build every line to count its rows.
        VStack(spacing: 0) {
            switch line.id {
            case .day(let day):
                Text(day.dayHeading)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(Color.mute)
                    .padding(EdgeInsets(top: 6, leading: 24, bottom: 4, trailing: 24))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
            case .thread(let id):
                let row = list.rows[id]
                Button { open(id) } label: { ThreadRow(thread: row) }
                    .buttonStyle(RowButtonStyle())
                    .padding(.horizontal, 4)
                    .task(id: row == nil) { await list.show(line.position) }
            }
        }
        .swipeActions(edge: .trailing) {
            if case .thread(let id) = line.id, let folder = list.folder, folder.canArchive {
                Button("Archive", image: .archive) { Task { await list.archive(id, in: folder) } }.tint(.swipe)
            }
        }
    }
}

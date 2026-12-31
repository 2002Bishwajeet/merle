import SwiftUI

/// A snoozed conversation: it opens, comes back now, or waits for another time.
struct SnoozedRow: View {
    let snoozed: SnoozedThread
    let list: MailList
    let open: () -> Void

    var body: some View {
        Button(action: open) { ThreadRow(thread: snoozed.row, isDated: true) }
            .buttonStyle(RowButtonStyle())
            .padding(.horizontal, 4)
            .contextMenu { actions }
            .swipeActions(edge: .trailing) { actions.tint(.swipe) }
    }

    @ViewBuilder private var actions: some View {
        Button("Back to \(list.title(of: snoozed.folder)) now", image: .inbox) { Task { await list.unsnooze(snoozed.chosen) } }
        Button("Change time", image: .alarmClock) { list.perform(.snooze, on: [snoozed.chosen]) }
    }
}

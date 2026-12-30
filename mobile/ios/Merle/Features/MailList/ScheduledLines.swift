import SwiftUI

/// What waits to be sent, under the time it goes out at.
struct ScheduledLines: View {
    let list: MailList
    let session: Session
    let open: (UInt64) -> Void

    var body: some View {
        if list.scheduled.isEmpty { QuietView.scheduled.plainRow() }
        ForEach(list.scheduled, id: \.row.id) { message in
            if isFirst(message) { heading(of: message.leaving).plainRow() }
            ScheduledRow(message: message, list: list, session: session) { open(message.row.id) }.plainRow()
        }
    }

    private func heading(of leaving: Leaving) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            DayHeading(title: leaving.heading)
            if leaving == .whenOnline {
                Text("Goes out once the server is reachable").font(.footnote).foregroundStyle(Color.mute).padding(.horizontal, 24)
            }
        }
    }

    /// Whether the one before it goes out at another time.
    private func isFirst(_ message: ScheduledMessage) -> Bool {
        let place = list.scheduled.firstIndex(of: message) ?? 0
        return place == 0 || list.scheduled[place - 1].leaving.heading != message.leaving.heading
    }
}

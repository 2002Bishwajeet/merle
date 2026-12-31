import SwiftUI

/// What waits to be sent, under the time it goes out at, or what it waits for.
struct ScheduledLines: View {
    let list: MailList
    let session: Session
    let open: (UInt64) -> Void

    var body: some View {
        if list.scheduled.isEmpty { QuietView.scheduled.plainRow() }
        ForEach(list.scheduled, id: \.leaving) { group in
            heading(of: group.leaving).plainRow()
            ForEach(group.messages, id: \.id) { message in
                ScheduledRow(message: message, isLeaving: group.leaving == .onItsWay, session: session) { open(message.id) }.plainRow()
            }
        }
    }

    private func heading(of leaving: Leaving) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            DayHeading(title: leaving.heading)
            if leaving == .whenOnline {
                Text(session.link.stopped ?? String(localized: "Goes out once the server is reachable")).font(.footnote).foregroundStyle(Color.mute).padding(.horizontal, 24)
            }
        }
    }
}

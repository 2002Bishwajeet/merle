import SwiftUI

/// What can be done with the conversation besides what the reader's bar has.
struct MoreActions: View {
    let reader: Reader
    let choose: (MoreChoice) -> Void

    var body: some View {
        let (newest, here) = (reader.newest, reader.here)
        Section {
            if (newest?.correspondents ?? 0) > 1 { row("Reply all", .replyAll, .answer(.replyAll)) }
            row("Forward", .forward, .answer(.forward))
        }
        Section {
            if here?.canSnooze == true {
                TimeMenu { choose(.snooze($0)) } pickDate: { choose(.pickDate) } label: { Label("Snooze", image: .alarmClock) }
            }
            if here?.canMove == true { row("Move…", .folderInput, .pickPlace) }
            if reader.canMarkUnread { row("Mark unread", .mail, .markUnread) }
        }
        Section {
            if here?.unsubscribe != nil { row("Unsubscribe…", .mailX, .unsubscribe) }
            if here?.canJunk == true { row("Junk", .octagonAlert, .junk) }
            if here?.canUnjunk == true { row("Not junk", .inbox, .notJunk) }
            if let newest, newest.body != .notDownloaded { row("Print…", .printer, .print) }
        }
    }

    private func row(_ title: LocalizedStringKey, _ icon: ImageResource, _ choice: MoreChoice) -> some View {
        Button(title, image: icon) { choose(choice) }
    }
}

import SwiftUI

/// What can be done with the conversation besides what the reader's bar has.
struct MoreActions: View {
    let reader: Reader
    let choose: (MoreChoice) -> Void
    let snooze: () -> Void
    let move: () -> Void

    var body: some View {
        let (newest, here) = (reader.newest, reader.here)
        if (newest?.correspondents ?? 0) > 1 {
            row("Reply all", .replyAll) { choose(.answer(.replyAll)) }
        }
        row("Forward", .forward) { choose(.answer(.forward)) }
        VStack(spacing: 0) {
            if here?.canSnooze == true { row("Snooze…", .alarmClock, action: snooze) }
            if here?.canMove == true { row("Move…", .folderInput, action: move) }
            if reader.canMarkUnread { row("Mark unread", .mail) { choose(.markUnread) } }
        }
        .padding(.vertical, 12)
        if here?.unsubscribe != nil { row("Unsubscribe…", .mailX) { choose(.unsubscribe) } }
        if here?.canJunk == true { row("Junk", .octagonAlert) { choose(.junk) } }
        if here?.canUnjunk == true { row("Not junk", .inbox) { choose(.notJunk) } }
        if let newest, newest.body != .notDownloaded { row("Print…", .printer) { choose(.print) } }
    }

    private func row(_ title: LocalizedStringResource, _ icon: ImageResource, action: @escaping () -> Void) -> some View {
        SheetRow(title: String(localized: title), icon: icon, action: action)
    }
}

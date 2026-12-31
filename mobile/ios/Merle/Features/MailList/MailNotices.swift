import SwiftUI

/// Above the mail: why none comes in, and the messages that came back.
struct MailNotices: View {
    let list: MailList
    let session: Session
    let signInAgain: (MailAccount) -> Void
    let openDraft: (UInt64) -> Void

    var body: some View {
        ForEach(list.accounts.filter { list.shown.contains($0) || session.refusals[$0.id] != nil }) { account in
            SyncNotice(account: account, session: session, isOneOfMany: list.accounts.count > 1) { signInAgain(account) }.plainRow()
        }
        ForEach(session.unsent) { message in
            Notice(words: message.reason, action: "Open message") { openDraft(message.id) }.plainRow()
        }
    }
}

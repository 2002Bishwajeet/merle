import SwiftUI

/// Why no new mail of `account` comes in, above the list; nothing while it does.
struct SyncNotice: View {
    let account: MailAccount
    let session: Session
    /// Whether the mail of other accounts is shown as well.
    let isOneOfMany: Bool
    let signInAgain: () -> Void

    var body: some View {
        if let refusal = session.refusal(of: account.id) {
            RefusedNotice(words: refusal, update: signInAgain)
        } else {
            switch session.link(of: account.id) {
            // It names the account itself.
            case .noPassword(let reason): Notice(words: reason, action: "Sign in again", act: signInAgain)
            case .waiting(let reason), .refused(let reason), .ended(let reason):
                Notice(words: isOneOfMany ? "\(account.person.email): \(reason)" : reason)
            case .connecting, .gettingMail, .inStep: EmptyView()
            }
        }
    }
}

extension Session.Link {
    /// Whether what is handed over goes out by itself.
    var canSend: Bool {
        switch self {
        case .connecting, .gettingMail, .inStep: true
        case .waiting, .refused, .noPassword, .ended: false
        }
    }

    /// "Getting mail, 3,120 of 5,040".
    var progress: String? {
        guard case .gettingMail(let stored, let total) = self else { return nil }
        return String(localized: "Getting mail, \(stored.formatted()) of \(total.formatted())")
    }
}

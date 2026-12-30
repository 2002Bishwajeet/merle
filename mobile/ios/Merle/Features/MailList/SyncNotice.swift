import SwiftUI

/// Why no new mail comes in, above the list; nothing while it does.
struct SyncNotice: View {
    let link: Session.Link
    let signInAgain: () -> Void

    var body: some View {
        switch link {
        case .refused(let reason): Notice(words: reason, action: "Sign in again", act: signInAgain)
        case .waiting(let reason), .ended(let reason): Notice(words: reason)
        case .connecting, .gettingMail, .inStep: EmptyView()
        }
    }
}

extension Session.Link {
    /// "Getting mail, 3,120 of 5,040".
    var progress: String? {
        guard case .gettingMail(let stored, let total) = self else { return nil }
        return String(localized: "Getting mail, \(stored.formatted()) of \(total.formatted())")
    }
}

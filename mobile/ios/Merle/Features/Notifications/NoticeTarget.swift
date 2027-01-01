import Foundation

/// What a notification opens: the email it is about, or else the account's Inbox. The system keeps it, by ids alone.
struct NoticeTarget: Equatable {
    let account: UInt64
    var email: NoticeEmail?

    var kept: [String: UInt64] {
        var kept = ["account": account]
        if let email { kept.merge(["folder": email.folder, "thread": email.thread, "message": email.message]) { $1 } }
        return kept
    }
}

extension NoticeTarget {
    init?(kept: [AnyHashable: Any]) {
        let id = { (name: String) in kept[name] as? UInt64 }
        guard let account = id("account") else { return nil }
        self.init(account: account)
        if let folder = id("folder"), let thread = id("thread"), let message = id("message") {
            email = NoticeEmail(folder: folder, thread: thread, message: message)
        }
    }
}

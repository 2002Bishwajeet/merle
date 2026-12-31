/// A notification as the system shows it.
struct Raised: Equatable {
    let id: String
    let title: String
    let body: String
    let sound: Bool
    let target: NoticeTarget
}

extension Raised {
    init(_ notice: MailNotice) {
        self.init(
            id: String(notice.id), title: notice.title, body: notice.body, sound: notice.sound,
            target: NoticeTarget(account: notice.account, email: notice.opens)
        )
    }

    /// One message has one notification, which says how it goes with it now.
    static func id(of draft: UInt64) -> String { "sending-\(draft)" }

    /// What became of a message that was due while the app was closed. It never says which.
    init?(_ news: SyncNews, of account: UInt64) {
        let (draft, title, body): (UInt64, String, String)
        switch news {
        case .sent(let id): (draft, title, body) = (id, String(localized: "Message sent"), "")
        case .queued(let id):
            (draft, title, body) = (id, String(localized: "Message waiting"), String(localized: "Merle sends it once the server can be reached."))
        case .notSent(let id, _): (draft, title, body) = (id, String(localized: "Message not sent"), String(localized: "It's back in Drafts."))
        default: return nil
        }
        self.init(id: Self.id(of: draft), title: title, body: body, sound: false, target: NoticeTarget(account: account))
    }
}

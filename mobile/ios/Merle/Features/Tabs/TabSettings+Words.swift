import Foundation

extension TabSettings {
    var isPrimary: Bool { id == "primary" }

    /// What it takes: "Offers and newsletters", or of the user's own "2 senders, 2 words, a mailing list".
    var takes: String {
        switch id {
        case "primary": return String(localized: "Everything no other tab takes")
        case "updates": return String(localized: "Receipts, bookings, codes and notices")
        case "promotions": return String(localized: "Offers and newsletters")
        case "social": return String(localized: "Networks and the people on them")
        case "forums": return String(localized: "Mailing lists you can answer")
        default: break
        }
        let count = { (field: TabEditor.Field) in rules.count { $0.field == field } }
        let (senders, words, lists) = (count(.from), count(.subject), count(.list))
        let parts = [
            senders == 0 ? nil : senders == 1 ? String(localized: "a sender") : String(localized: "\(senders) senders"),
            words == 0 ? nil : words == 1 ? String(localized: "a word") : String(localized: "\(words) words"),
            lists == 0 ? nil : lists == 1 ? String(localized: "a mailing list") : String(localized: "\(lists) mailing lists"),
        ].compactMap(\.self)
        guard let first = parts.first else { return String(localized: "What you move here") }
        return ([first.prefix(1).capitalized + first.dropFirst()] + parts.dropFirst()).joined(separator: ", ")
    }

    /// "5 messages in your Inbox belong here".
    static func belonging(_ count: UInt64) -> String {
        switch count {
        case 0: String(localized: "Nothing in your Inbox matches yet.")
        case 1: String(localized: "1 message in your Inbox belongs here")
        default: String(localized: "\(count) messages in your Inbox belong here")
        }
    }
}

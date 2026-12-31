import Foundation

extension MailList {
    /// A line of the list: a day's heading or a conversation, and where it stands.
    struct Line: Identifiable, Equatable, Sendable {
        enum ID: Hashable, Sendable {
            case day(Date)
            case thread(Chosen)

            var thread: Chosen? { if case .thread(let chosen) = self { chosen } else { nil } }
        }

        let id: ID
        let position: Int
    }
}

extension MailList.Line {
    /// `listed`, newest first, with a heading above the first conversation of each day.
    static func lines(of listed: [Listed], in calendar: Calendar) -> [Self] {
        var lines: [Self] = []
        lines.reserveCapacity(listed.count + listed.count / 8)
        var day: DateInterval?
        for conversation in listed {
            if let date = conversation.date, day.map({ date < $0.start || date >= $0.end }) ?? true,
                let its = calendar.dateInterval(of: .day, for: date)
            {
                day = its
                lines.append(Self(id: .day(its.start), position: lines.count))
            }
            lines.append(Self(id: .thread(Chosen(folder: conversation.folder, thread: conversation.id)), position: lines.count))
        }
        return lines
    }
}

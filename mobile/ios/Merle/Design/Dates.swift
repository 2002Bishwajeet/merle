import Foundation

extension Date {
    /// "Today", "Yesterday", "Tomorrow", "Tuesday 8 December", and with the year outside this one.
    var dayHeading: String {
        let calendar = Calendar.current
        if calendar.isDateInToday(self) { return String(localized: "Today") }
        if calendar.isDateInYesterday(self) { return String(localized: "Yesterday") }
        if calendar.isDateInTomorrow(self) { return String(localized: "Tomorrow") }
        let day = FormatStyle.dateTime.weekday(.wide).day().month(.wide)
        return formatted(isThisYear ? day : day.year())
    }

    /// "Tomorrow, 08:00", "Monday 28 December, 08:00".
    var timeHeading: String { "\(dayHeading), \(formatted(date: .omitted, time: .shortened))" }

    /// "Today, 08:49", "Yesterday, 17:20", "19 Dec, 10:02".
    var inReader: String {
        let time = formatted(date: .omitted, time: .shortened)
        return "\(shortDay), \(time)"
    }

    /// "today at 08:49", "19 December 2026 at 10:02".
    var inSentence: String {
        let formatter = DateFormatter()
        formatter.dateStyle = .long
        formatter.timeStyle = .short
        formatter.doesRelativeDateFormatting = true
        formatter.formattingContext = .middleOfSentence
        return formatter.string(from: self)
    }

    /// Of the days gone: "today", "yesterday", "on Wednesday", "on 19 December".
    var dayInSentence: String {
        let calendar = Calendar.current
        if calendar.isDateInToday(self) { return String(localized: "today") }
        if calendar.isDateInYesterday(self) { return String(localized: "yesterday") }
        // A week ago to the day, its name would mean today.
        let isThisWeek = calendar.date(byAdding: .day, value: -6, to: calendar.startOfDay(for: .now)).map { self >= $0 } ?? false
        return String(localized: "on \(isThisWeek ? formatted(.dateTime.weekday(.wide)) : longDay)")
    }

    /// "Today", "Yesterday", "19 Dec".
    var shortDay: String {
        let calendar = Calendar.current
        if calendar.isDateInToday(self) || calendar.isDateInYesterday(self) { return dayHeading }
        let day = FormatStyle.dateTime.day().month(.abbreviated)
        return formatted(isThisYear ? day : day.year())
    }

    /// Of the days to come: "15:00" for today, "Friday, 08:00" after.
    var soon: String {
        let time = formatted(date: .omitted, time: .shortened)
        return Calendar.current.isDateInToday(self) ? time : String(localized: "\(formatted(.dateTime.weekday(.wide))), \(time)")
    }

    /// "3 December".
    var longDay: String {
        let day = FormatStyle.dateTime.day().month(.wide)
        return formatted(isThisYear ? day : day.year())
    }

    private var isThisYear: Bool { Calendar.current.isDate(self, equalTo: .now, toGranularity: .year) }
}

private typealias FormatStyle = Date.FormatStyle

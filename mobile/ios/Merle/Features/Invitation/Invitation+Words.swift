import Foundation

extension Invitation {
    /// "Tuesday 12 January, 15:00 to 16:00", on the clock of `zone`.
    func when(in zone: TimeZone = .current, locale: Locale = .current, now: Date = .now) -> String? {
        guard let starts else { return nil }
        let first = starts.shown(in: zone, locale: locale, now: now)
        guard let last = ends?.shown(in: zone, locale: locale, now: now) else { return first.whole }
        return String(localized: "\(first.whole) to \(first.day == last.day ? last.time ?? last.day : last.whole)")
    }
}

private extension MeetingTime {
    /// "Tuesday 12 January" with the year outside this one, and "15:00" unless it lasts whole days.
    func shown(in phone: TimeZone, locale: Locale, now: Date) -> (day: String, time: String?, whole: String) {
        let (date, zone, hasTime) = switch self {
        case .day(let year, let month, let day): (Self.date(year, month, day), TimeZone.gmt, false)
        case .at(let at): (at, phone, true)
        // The clock there, whatever the phone's is: written out in the zone it is reckoned in, it stays as it is.
        case .local(let year, let month, let day, let hour, let minute): (Self.date(year, month, day, hour, minute), .gmt, true)
        }
        let calendar = Calendar(identifier: .gregorian)
        let isThisYear = calendar.dateComponents(in: zone, from: date).year == calendar.dateComponents(in: phone, from: now).year
        let style = Date.FormatStyle(locale: locale, timeZone: zone).weekday(.wide).day().month(.wide)
        let day = date.formatted(isThisYear ? style : style.year())
        guard hasTime else { return (day, nil, day) }
        let time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, timeZone: zone))
        return (day, time, String(localized: "\(day), \(time)"))
    }

    static func date(_ year: Int16, _ month: UInt8, _ day: UInt8, _ hour: UInt8 = 0, _ minute: UInt8 = 0) -> Date {
        let parts = DateComponents(
            calendar: Calendar(identifier: .gregorian), timeZone: .gmt,
            year: Int(year), month: Int(month), day: Int(day), hour: Int(hour), minute: Int(minute)
        )
        return parts.date ?? .distantPast
    }
}

extension InvitationAnswer {
    static let offered: [Self] = [.accepted, .maybe, .declined]

    var title: String {
        switch self {
        case .accepted: String(localized: "Accept")
        case .maybe: String(localized: "Maybe")
        case .declined: String(localized: "Decline")
        }
    }
}

import Foundation

/// A time of day in minutes, as the system's pickers and words need it: on some day by a clock that never jumps.
struct QuietTime {
    let minutes: UInt16

    init(minutes: UInt16) { self.minutes = minutes }
    init(date: Date) {
        let day = 24 * 60
        minutes = UInt16((Int(date.timeIntervalSinceReferenceDate / 60) % day + day) % day)
    }

    var date: Date { Date(timeIntervalSinceReferenceDate: Double(minutes) * 60) }
    /// "22:00".
    var words: String { date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, timeZone: .gmt)) }
}

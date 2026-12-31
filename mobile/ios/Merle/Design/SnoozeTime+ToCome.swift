import Foundation

extension SnoozeTime {
    /// The usual times, from now on, in the phone's time zone.
    static func toCome() async -> [SnoozeTime] {
        await (try? blocking { snoozeTimes(zone: TimeZone.current.identifier) }) ?? []
    }
}

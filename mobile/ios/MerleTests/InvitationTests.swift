import Foundation
import Testing

@testable import Merle

@MainActor
struct InvitationTests {
    private let paris = TimeZone(identifier: "Europe/Paris")!
    private let british = Locale(identifier: "en_GB")
    /// 30 December 2026, 12:00 UTC.
    private let now = Date(timeIntervalSince1970: 1_798_632_000)

    private func invitation(from starts: MeetingTime?, to ends: MeetingTime?) -> Invitation {
        Invitation(
            title: "Rehearsal", starts: starts, ends: ends, repeats: nil, place: nil, people: nil, cancelled: false,
            notes: [], answers: nil, answer: nil, calendar: nil
        )
    }

    private func when(_ starts: MeetingTime?, _ ends: MeetingTime?, in zone: TimeZone, locale: Locale) -> String? {
        invitation(from: starts, to: ends).when(in: zone, locale: locale, now: now)?.replacing("\u{202F}", with: " ")
    }

    @Test func aMeetingIsOnThePhonesClock() {
        // 12 January 2027, 14:00 UTC.
        let starts = Date(timeIntervalSince1970: 1_799_762_400)
        let (from, to) = (MeetingTime.at(at: starts), MeetingTime.at(at: starts.addingTimeInterval(3_600)))
        #expect(when(from, to, in: paris, locale: british) == "Tuesday, 12 January 2027, 15:00 to 16:00")
        #expect(when(from, to, in: .gmt, locale: Locale(identifier: "en_US")) == "Tuesday, January 12, 2027, 2:00 PM to 3:00 PM")
        #expect(when(from, nil, in: paris, locale: british) == "Tuesday, 12 January 2027, 15:00")
        // In Auckland it runs past midnight.
        let auckland = TimeZone(identifier: "Pacific/Auckland")!
        #expect(when(.at(at: starts.addingTimeInterval(-7_200)), .at(at: starts), in: auckland, locale: british) == "Wednesday, 13 January 2027, 1:00 to 3:00")
        #expect(when(.at(at: starts.addingTimeInterval(-10_800)), .at(at: starts.addingTimeInterval(-7_200)), in: auckland, locale: british)
            == "Wednesday, 13 January 2027, 0:00 to 1:00")
        #expect(when(.at(at: starts.addingTimeInterval(-14_400)), .at(at: starts), in: auckland, locale: british)
            == "Tuesday, 12 January 2027, 23:00 to Wednesday, 13 January 2027, 3:00")
        #expect(when(nil, nil, in: paris, locale: british) == nil)
    }

    @Test func wholeDaysAndAnUnknownClockStayAsTheyAreWritten() throws {
        let zone = try #require(TimeZone(identifier: "Pacific/Kiritimati"))
        let day = MeetingTime.day(year: 2026, month: 12, day: 31)
        #expect(when(day, nil, in: zone, locale: british) == "Thursday 31 December")
        #expect(when(day, .day(year: 2027, month: 1, day: 2), in: zone, locale: british) == "Thursday 31 December to Saturday, 2 January 2027")
        let local = { (hour: UInt8) in MeetingTime.local(year: 2026, month: 12, day: 31, hour: hour, minute: 30) }
        #expect(when(local(9), local(10), in: zone, locale: british) == "Thursday 31 December, 9:30 to 10:30")
        // An hour the phone's own clock skipped.
        let skipped = MeetingTime.local(year: 2026, month: 3, day: 29, hour: 2, minute: 30)
        #expect(when(skipped, nil, in: paris, locale: british) == "Sunday 29 March, 2:30")
    }

    @Test func anAnswerIsShownAndHandedOver() async throws {
        let list = try await samples()
        let session = Session { [mail = list.mail] in mail }
        await session.load()
        guard case .signedIn(let shown) = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
        let reader = try await open("Sketch of the programme", in: shown)
        let message = try #require(reader.newest)
        let invitation = try #require(message.invitation)
        #expect(invitation.title == "The programme" && invitation.answer == nil && invitation.calendar != nil)
        #expect(invitation.answers == "Your answer goes to marek@example.org")
        await session.answer(message.id, .maybe)
        #expect(shown.toast?.text == "Sending")
        await reader.readAgain(message)
        #expect(reader.newest?.invitation?.answer == .maybe)
        // What waits to be sent goes on while the app leaves the screen.
        session.isOnScreen(true)
        session.isOnScreen(false)
        #expect(session.isFinishing)
        // It isn't given twice.
        await session.answer(message.id, .maybe)
        #expect(shown.toast?.text == "This invitation can't be answered that way now.")
        session.hear(.waiting(reason: "no network"))
    }
}

import Foundation
import Testing

@testable import Merle

/// What was handed over to be sent: undone, at a time, and waiting for the server.
@MainActor
struct SendingTests {
    /// Nothing is ever sent: no sync runs, or it has no password.
    private func session(patience: Duration = .seconds(5)) async throws -> (Session, MailList) {
        let session = Session(patience: patience) { try await Mail.withSamples() }
        await session.load()
        return (session, try #require(session.shownList))
    }

    private func written(_ subject: String, in list: MailList) async throws -> Composer {
        let composer = try await list.mail.newMessage()
        composer.typed[.to] = "nora@example.org"
        composer.subject = subject
        return composer
    }

    private func tomorrow() async throws -> Date { try #require(await SnoozeTime.toCome().first { $0.label == "Tomorrow" }).at }

    /// Handed over to go out tomorrow, and listed so.
    private func scheduled(_ subject: String, in list: MailList) async throws -> UInt64 {
        let composer = try await written(subject, in: list)
        let time = try await tomorrow()
        await composer.send(at: time)
        #expect(composer.ending == .scheduled(time))
        await list.refresh()
        #expect(list.scheduled.first { $0.row.id == composer.draft.id }?.leaving == .at(at: time))
        return composer.draft.id
    }

    @Test func theSecondsToUndoAreCountedDown() {
        let leaves = Date(timeIntervalSince1970: 1_800_000_000)
        let toast = Toast(text: "Sending", draft: 7, leaves: leaves)
        let at = { (seconds: Double) in leaves.addingTimeInterval(-seconds) }
        #expect([10, 9, 1.2, 0.3].map { toast.words(at: at($0)) } == ["Sending in 10 s", "Sending in 9 s", "Sending in 1 s", "Sending in 1 s"])
        #expect(toast.words(at: leaves) == "Sending")
        #expect(toast.canUndo(at: at(0.3)) && !toast.canUndo(at: leaves))
        #expect(Toast(text: "Scheduled", draft: 7).canUndo(at: leaves) && !Toast(text: "Sent").canUndo(at: leaves))
    }

    @Test func whatWasSentCanBeUndoneForAsLongAsSettingsSay() async throws {
        let (session, list) = try await session()
        let composer = try await written("Lisbon", in: list)
        let before = Date.now
        await composer.send()
        guard case .sent(let leaves) = composer.ending else {
            Issue.record("\(String(describing: composer.ending))")
            return
        }
        // The store keeps whole seconds.
        #expect(leaves.timeIntervalSince(before) > 9 && leaves.timeIntervalSinceNow <= 10)
        session.handedOver(composer.draft.id, leaves: leaves)
        #expect(list.toast?.draft == composer.draft.id && list.toast?.leaves == leaves)
        await list.refresh()
        #expect(list.scheduled.isEmpty, "it can still be undone")

        let again = try await Composer(list.mail.draft(composer.draft.id), mail: list.mail)
        #expect(again.subject == "Lisbon" && !again.isTakenBack)
        await again.close()
        #expect(again.ending == .inDrafts)
    }

    @Test func whatWaitsForItsTimeIsListedAndOpensAgainAsADraft() async throws {
        let list = try await samples()
        let id = try await scheduled("Lisbon", in: list)
        #expect(list.scheduled.map(\.row.subject) == ["Lisbon"])

        let again = try await Composer(list.mail.draft(id), mail: list.mail)
        #expect(again.isTakenBack && again.subject == "Lisbon")
        await again.close()
        #expect(again.ending == .inDrafts)
        await list.refresh()
        #expect(list.scheduled.isEmpty)
        #expect(try await list.mail.draftsHere(list.account.id).map(\.subject) == ["Lisbon"])
    }

    @Test func aTimePickedIsKeptWhileSomethingIsAsked() async throws {
        let list = try await samples()
        let composer = try await written("", in: list)
        let time = try await tomorrow()
        await composer.send(at: time)
        #expect(composer.asks && composer.ending == nil && composer.time == time)
        await composer.send(at: composer.time, asItIs: true)
        #expect(composer.ending == .scheduled(time))
    }

    @Test func scheduledIsShownUntilAMailboxIsChosen() async throws {
        let list = try await samples()
        await list.openScheduled()
        #expect(list.isScheduledOpen)
        await list.choose(try #require(list.folder))
        #expect(!list.isScheduledOpen)
    }

    @Test func aScheduledMessageGetsAnotherTimeOrIsDeleted() async throws {
        let list = try await samples()
        let id = try await scheduled("Lisbon", in: list)
        let later = try await tomorrow().addingTimeInterval(3_600)
        await list.reschedule(id, at: later)
        #expect(list.scheduled.map(\.leaving) == [.at(at: later)])
        #expect(list.toast?.text == "Scheduled for \(later.inSentence)")

        await list.deleteScheduled(id)
        #expect(list.scheduled.isEmpty && list.toast?.text == "Message deleted")
        #expect(try await list.mail.draftsHere(list.account.id).isEmpty)
        // It is gone, and said to be.
        await list.reschedule(id, at: later)
        #expect(list.toast?.text == "This email isn't here anymore.")
    }

    @Test func whatIsSentWithoutAServerIsQueued() async throws {
        let (session, list) = try await session(patience: .zero)
        let id = try await scheduled("Lisbon", in: list)
        await session.sendNow(id)
        #expect(list.scheduled.map(\.leaving) == [.whenOnline])
        try await until { list.toast?.text == "Queued, will send when online" }
        // It is still handed over, and goes once the server is there.
        session.hear(.sent(draft: id))
        #expect(list.toast?.text == "Sent")
    }

    @Test func anOfflinePhoneQueuesAtOnce() async throws {
        let (session, list) = try await session(patience: .seconds(3_600))
        session.hear(.waiting(reason: "no network"))
        await session.sendNow(try await scheduled("Lisbon", in: list))
        try await until { list.toast?.text == "Queued, will send when online" }
    }

    @Test func newsOfOneMessageLeavesTheUndoOfAnother() async throws {
        let (session, list) = try await session()
        session.handedOver(7, leaves: .now.addingTimeInterval(3_600))
        session.hear(.sent(draft: 8))
        #expect(list.toast?.draft == 7)
        session.hear(.sent(draft: 7))
        #expect(list.toast?.text == "Sent" && list.toast?.draft == nil)
        // Once it can't be undone, the news of another shows.
        session.handedOver(9, leaves: .now)
        session.hear(.sent(draft: 8))
        #expect(list.toast?.text == "Sent")
    }

    @Test func leavingTheAppSendsWhatCouldBeUndoneAndKeepsTheTimeOfTheRest() async throws {
        let (session, list) = try await session()
        session.isOnScreen(true)
        let later = try await scheduled("Lisbon", in: list)
        let composer = try await written("Porto", in: list)
        await composer.send()
        session.handedOver(composer.draft.id, leaves: .now.addingTimeInterval(3_600))
        session.isOnScreen(false)
        #expect(list.toast == nil)
        var leaving: [UInt64: Leaving] = [:]
        for _ in 0..<100 where leaving[composer.draft.id] == nil {
            leaving = Dictionary(uniqueKeysWithValues: try await list.mail.scheduled().map { ($0.row.id, $0.leaving) })
        }
        #expect(leaving == [composer.draft.id: .whenOnline, later: .at(at: try await tomorrow())])
    }

    @Test func aChangeNobodyCanTakeBackHasNoUndo() async throws {
        let list = try await samples()
        await list.move("Archived") { Lasting(noHandle: .init()) }
        #expect(list.toast?.text == "Archived" && list.toast?.canUndo(at: .now) == false)
    }

    @Test func aTimeToComeHeadsWhatGoesOutThen() throws {
        let calendar = Calendar.current
        let morning = try #require(calendar.nextDate(after: calendar.startOfDay(for: .now), matching: DateComponents(hour: 8), matchingPolicy: .nextTime))
        let time = morning.formatted(date: .omitted, time: .shortened)
        let day = { (count: Int) in calendar.date(byAdding: .day, value: count, to: morning) ?? morning }
        #expect(Leaving.at(at: day(1)).heading == "Tomorrow, \(time)")
        #expect(Leaving.at(at: day(3)).heading == "\(day(3).dayHeading), \(time)")
        #expect(day(3).dayHeading.hasPrefix(day(3).formatted(.dateTime.weekday(.wide))))
        #expect([Leaving.whenOnline, .onItsWay].map(\.heading) == ["When online", "Sending"])
    }
}

/// A change its server can't be asked to take back.
private final class Lasting: Undoable, @unchecked Sendable {
    override func canUndo() -> Bool { false }
}

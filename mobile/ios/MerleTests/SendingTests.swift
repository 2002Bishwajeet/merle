import Foundation
import Testing

@testable import Merle

/// What was handed over to be sent: undone, at a time, and waiting for the server.
@MainActor
struct SendingTests {
    private func written(_ subject: String, in list: MailList) async throws -> Composer {
        address(try await list.mail.newMessage(), subject)
    }

    /// Written over the mail, as the app does.
    private func written(_ subject: String, in session: Session) async throws -> Composer {
        let list = try #require(session.list)
        await session.write { try await list.mail.write(from: list.account.id) }
        return address(try #require(session.composer), subject)
    }

    private func address(_ composer: Composer, _ subject: String) -> Composer {
        composer.typed[.to] = "nora@example.org"
        composer.subject = subject
        return composer
    }

    private func leaving(_ list: MailList) async throws -> [UInt64: Leaving] {
        let pairs = try await list.mail.scheduled().flatMap { group in group.messages.map { ($0.id, group.leaving) } }
        return Dictionary(uniqueKeysWithValues: pairs)
    }

    private func tomorrow() async throws -> Date { try #require(await SnoozeTime.toCome().first { $0.label == "Tomorrow" }).at }

    /// Handed over to go out tomorrow, and listed so.
    private func scheduled(_ subject: String, in list: MailList) async throws -> UInt64 {
        let composer = try await written(subject, in: list)
        let time = try await tomorrow()
        await composer.send(at: time)
        #expect(composer.ending == .scheduled(time))
        await list.refresh()
        #expect(try await leaving(list)[composer.draft.id] == .at(at: time))
        return composer.draft.id
    }

    @Test func theSecondsToUndoAreCountedDown() {
        let leaves = Date(timeIntervalSince1970: 1_800_000_000)
        let toast = Toast(text: "Sending", draft: 7, leaves: leaves)
        let at = { (seconds: Double) in leaves.addingTimeInterval(-seconds) }
        // Ten seconds and a part of one, as the time it leaves is a whole second.
        #expect([10.9, 10, 9.9, 1.2, 0.3].map { toast.words(at: at($0)) } == [10, 10, 9, 1, 1].map { "Sending in \($0) s" })
        #expect(toast.words(at: leaves) == "Sending")
        #expect(toast.canUndo(at: at(0.3)) && !toast.canUndo(at: leaves))
        #expect(Toast(text: "Scheduled", draft: 7).canUndo(at: leaves) && !Toast(text: "Sent").canUndo(at: leaves))
    }

    @Test func whatWasSentCanBeUndoneForAsLongAsSettingsSay() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        let composer = try await written("Lisbon", in: session)
        let before = Date.now
        await session.send(composer)
        guard case .sent(let leaves) = composer.ending else {
            Issue.record("\(String(describing: composer.ending))")
            return
        }
        #expect(leaves.timeIntervalSince(before) >= 10 && leaves.timeIntervalSinceNow <= 11)
        #expect(session.composer == nil && list.toast?.draft == composer.draft.id && list.toast?.leaves == leaves)
        await list.refresh()
        #expect(list.scheduled.isEmpty, "it can still be undone")

        await session.undo(try #require(list.toast))
        let again = try #require(session.composer)
        #expect(again.subject == "Lisbon" && !again.isTakenBack)
        await again.close()
        #expect(again.ending == .inDrafts && session.composer == nil && list.toast?.text == "Saved in Drafts")
        session.toast = nil
        #expect(list.toast == nil, "it was undone")
    }

    @Test func theUndoOfAMessageComesBackAfterAnotherToast() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        session.handedOver(7, leaves: .now.addingTimeInterval(3_600))
        session.handedOver(8, leaves: .now.addingTimeInterval(3_601))
        await list.archive(try await open("Invoice 218", in: list).thread, in: try #require(list.folder))
        #expect(list.toast?.text == "Archived")
        session.toast = nil
        #expect(list.toast?.draft == 8 && list.toast?.canUndo(at: .now) == true, "the newest first")
        await list.archive(try await open("Two proofs of the winter poster", in: list).thread, in: try #require(list.folder))
        await session.undo(try #require(list.toast))
        #expect(list.toast?.draft == 8, "undoing something else ends its toast as well")

        // Not over a message being written, but after it.
        let composer = try await written("", in: session)
        #expect(list.toast == nil)
        session.toast = nil
        #expect(list.toast == nil)
        session.forget(8)
        await composer.discard()
        #expect(list.toast?.draft == 7)

        session.handedOver(9, leaves: .now)
        session.forget(7)
        session.toast = nil
        #expect(list.toast == nil, "it left")
    }

    @Test func theNewsOfAMessageLeavesWhatElseCanBeUndone() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        session.handedOver(7)
        await list.archive(try await open("Invoice 218", in: list).thread, in: try #require(list.folder))
        session.hear(.queued(draft: 7))
        session.hear(.sent(draft: 7))
        #expect(list.toast?.text == "Archived" && list.toast?.canUndo(at: .now) == true)
    }

    @Test func whatWaitsForItsTimeIsListedAndOpensAgainAsADraft() async throws {
        let list = try await samples()
        let id = try await scheduled("Lisbon", in: list)
        #expect(list.scheduled.flatMap(\.messages).map(\.subject) == ["Lisbon"] && list.scheduledCount == 1)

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
        #expect(composer.question != nil && composer.ending == nil && composer.time == time)
        await composer.send(at: composer.time, asItIs: true)
        #expect(composer.ending == .scheduled(time))
    }

    /// Something is asked about it, and meanwhile the time comes.
    @Test func aTimeThatHasPassedSendsNothingAndAnotherCanBePicked() async throws {
        let list = try await samples()
        let composer = try await written("", in: list)
        let soon = Date.now.addingTimeInterval(1)
        await composer.send(at: soon)
        #expect(composer.question != nil)
        try await until { soon < .now }
        await composer.send(at: composer.time, asItIs: true)
        #expect(composer.ending == nil && composer.problem == "Pick a time that hasn't passed yet.")
        #expect(try await leaving(list).isEmpty)
        composer.problem = nil
        let time = try await tomorrow()
        await composer.send(at: time, asItIs: true)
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
        let (session, list) = try await samplesInASession()
        let id = try await scheduled("Lisbon", in: list)
        let later = try await tomorrow().addingTimeInterval(3_600)
        try await session.reschedule(id, at: later)
        #expect(list.scheduled.map(\.leaving) == [.at(at: later)])
        #expect(list.toast?.text == "Scheduled for \(later.inSentence)")
        list.toast = nil
        let refused = await #expect(throws: MailError.self) { try await session.reschedule(id, at: .now.addingTimeInterval(-60)) }
        #expect(refused?.words == "Pick a time that hasn't passed yet." && list.toast == nil)
        #expect(try await leaving(list) == [id: .at(at: later)])

        await session.deleteScheduled(id)
        #expect(list.scheduled.isEmpty && list.toast?.text == "Message deleted")
        #expect(try await list.mail.draftsHere(list.account.id).isEmpty)
        // It is gone, and said to be.
        await session.sendNow(id)
        #expect(list.toast?.text == "This email isn't here anymore.")
    }

    @Test func whatIsNoLongerLeavingKeepsNoTimeInTheBackground() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        let ids = [try await scheduled("Lisbon", in: list), try await scheduled("Porto", in: list)]
        for id in ids { await session.sendNow(id) }
        try await until { session.link.stopped != nil }
        session.hear(.inStep)
        session.isOnScreen(false)
        try await Task.sleep(for: .milliseconds(300))
        #expect(session.isFinishing)
        session.isOnScreen(true)
        try await session.reschedule(ids[0], at: tomorrow())
        await session.deleteScheduled(ids[1])
        session.hear(.inStep)
        session.isOnScreen(false)
        try await until { !session.isFinishing }
    }

    @Test func whatIsSentWithoutAServerIsQueued() async throws {
        let (session, list) = try await samplesInASession()
        let id = try await scheduled("Lisbon", in: list)
        await session.sendNow(id)
        #expect(list.scheduled.map(\.leaving) == [.whenOnline] && list.toast?.text == "Sending")
        session.hear(.queued(draft: id))
        #expect(list.toast?.text == "Queued, will send when online")
        // It is still handed over, and goes once the server is there.
        session.hear(.sent(draft: id))
        #expect(list.toast?.text == "Sent")
    }

    /// It was opened from Scheduled, and another message was begun before it was there.
    @Test func aMessageTakenOffItsTimeBehindAnotherIsSaid() async throws {
        let (session, list) = try await samplesInASession()
        let id = try await scheduled("Lisbon", in: list)
        await session.sendNow(id)
        let writing = try await written("Porto", in: session)
        await session.write { try await list.mail.draft(id) }
        #expect(session.composer === writing)
        #expect(writing.problem == "“Lisbon” won't be sent. It's in Drafts.")
        #expect(list.scheduled.isEmpty)
        #expect(try await list.mail.draftsHere(list.account.id).map(\.subject).contains("Lisbon"))
        await writing.discard()
        session.isOnScreen(true)
        session.isOnScreen(false)
        try await until { !session.isFinishing }
    }

    /// Send was tapped, and the phone locked before all of it was copied.
    @Test func whatIsHandedOverAfterTheAppLeftGoesOutAtOnce() async throws {
        let (session, list) = try await samplesInASession()
        let composer = try await written("Lisbon", in: session)
        session.isOnScreen(true)
        session.hear(.waiting(reason: "no network"))
        let sending = Task.immediate { await session.send(composer) }
        session.isOnScreen(false)
        #expect(session.isFinishing, "it isn't handed over yet")
        await sending.value
        #expect(composer.isSent && list.toast?.leaves == nil)
        // There is no password to send it with.
        try await until { !session.isFinishing }
        try await untilLeaving([composer.draft.id: .whenOnline], in: list)
    }

    /// The sync that is to send it had not begun when the app left.
    @Test func whatIsSentRightAfterTheAppCameBackStillGoesOut() async throws {
        let (session, list) = try await samplesInASession()
        let composer = try await written("Lisbon", in: session)
        session.isOnScreen(true)
        let sending = Task.immediate { await session.send(composer) }
        session.isOnScreen(false)
        await sending.value
        try await until { !session.isFinishing }
        guard case .refused = session.link else {
            Issue.record("no sync tried to send it: \(session.link)")
            return
        }
        try await untilLeaving([composer.draft.id: .whenOnline], in: list)
    }

    @Test func aScheduledMessageSentNowHasTimeInTheBackground() async throws {
        let (session, list) = try await samplesInASession()
        let id = try await scheduled("Lisbon", in: list)
        session.isOnScreen(true)
        let sending = Task.immediate { await session.sendNow(id) }
        session.isOnScreen(false)
        #expect(session.isFinishing, "it isn't handed over yet")
        await sending.value
        try await until { !session.isFinishing }
        try await untilLeaving([id: .whenOnline], in: list)
    }

    /// Through mobile/fake-mail-server.py, which takes three seconds over it. An earlier run of the app handed it over,
    /// which this one knows only from the store.
    @Test func aMessageGoesOutAtItsTimeAndIsNotCutOffWhenTheAppIsLeft() async throws {
        let mail = try await signedIn(as: "sending").mail
        let composer = try await mail.newMessage()
        composer.typed[.to] = "slowly@example.org"
        composer.subject = "Lisbon"
        let soon = Date(timeIntervalSince1970: (Date.now.timeIntervalSince1970 + 4).rounded())
        await composer.send(at: soon)
        #expect(composer.ending == .scheduled(soon))

        let session = Session { mail }
        await session.load()
        let list = try #require(session.shownList)
        session.isOnScreen(true)
        for _ in 0..<500 where try await leaving(list)[composer.draft.id] != .onItsWay { try await Task.sleep(for: .milliseconds(20)) }
        #expect(try await leaving(list) == [composer.draft.id: .onItsWay])
        #expect(Date.now >= soon.addingTimeInterval(-1), "it went before its time")
        session.isOnScreen(false)
        try await Task.sleep(for: .milliseconds(300))
        // Not even when the sync itself can't get through just then.
        session.hear(.waiting(reason: "no network"))
        try await Task.sleep(for: .milliseconds(300))
        #expect(session.isFinishing, "it is still being sent")
        try await until { !session.isFinishing }
        #expect(try await leaving(list).isEmpty)

        // The next sync would bring back what was cut off.
        session.isOnScreen(true)
        try await until { session.link == .inStep }
        #expect(session.unsent.isEmpty)
        #expect(try await list.mail.draftsHere(list.account.id).isEmpty)
        session.isOnScreen(false)
    }

    /// Whoever is typed last is only looked at once Send was tapped.
    @Test(arguments: [
        ("nora@example.org", "Everyone needs a key before Merle can encrypt. nora@example.org has none that Merle knows."),
        ("carol@example.net", "Bcc recipients can't read encrypted mail."),
    ])
    func aMessageThatWasToBeEncryptedIsNotSentInTheClearUnasked(address: String, why: String) async throws {
        let list = try await samples()
        for time in [nil, try await tomorrow()] {
            let composer = try await list.mail.newMessage()
            composer.typed[.to] = "ines@example.org"
            composer.subject = "Lisbon"
            await composer.keep()
            #expect(composer.state.encrypted)
            composer.typed[.bcc] = address
            await composer.send(at: time)
            #expect(composer.question == "It won't be encrypted. \(why)")
            #expect(composer.ending == nil && !composer.state.encrypted)
            // Said to be fine, and shown as it is, it goes.
            await composer.send(at: composer.time, asItIs: true)
            #expect(composer.ending != nil)
        }
    }

    @Test func withoutAPasswordItIsSaidWhyNothingGoesOut() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        try await until { session.link.stopped != nil }
        let leaves = Date.now.addingTimeInterval(1)
        session.handedOver(7, leaves: leaves)
        #expect(list.toast?.draft == 7)
        try await until { list.toast?.text == "This phone no longer has the password of bea@example.org." }
        #expect(.now >= leaves)
    }

    /// Its row in Drafts, in place of Undo.
    @Test func aMessageOpenedWhileItCanBeUndoneIsSaidToBeTakenBack() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        let id = try await written("Lisbon", in: session).draft.id
        await session.send(try #require(session.composer))
        await session.write { try await list.mail.draft(id) }
        let again = try #require(session.composer)
        #expect(again.isTakenBack && again.draft.id == id)
        await session.send(again)

        let writing = try await written("Porto", in: session)
        await session.write { try await list.mail.draft(id) }
        #expect(writing.problem == "“Lisbon” won't be sent. It's in Drafts.")
        writing.problem = nil
        await session.write(isUndone: true) { try await list.mail.draft(writing.draft.id) }
        #expect(session.composer === writing && writing.problem == nil, "it is open already")
        await writing.discard()
        #expect(session.toast == nil, "nothing is being sent")
    }

    @Test func newsOfOneMessageLeavesTheUndoOfAnother() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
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
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        let later = try await scheduled("Lisbon", in: list)
        let composer = try await written("Porto", in: session)
        await session.send(composer)
        session.isOnScreen(false)
        #expect(list.toast == nil)
        try await untilLeaving([composer.draft.id: .whenOnline, later: .at(at: try await tomorrow())], in: list)
    }

    /// The time to undo ends beside what the test does.
    private func untilLeaving(_ expected: [UInt64: Leaving], in list: MailList) async throws {
        for _ in 0..<100 where try await leaving(list) != expected { try await Task.sleep(for: .milliseconds(20)) }
        #expect(try await leaving(list) == expected)
    }

    @Test func aChangeNobodyCanTakeBackHasNoUndo() async throws {
        let list = try await samples()
        await list.attempt("Archived") { Lasting(noHandle: .init()) }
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

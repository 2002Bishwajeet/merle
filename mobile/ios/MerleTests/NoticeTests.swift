import Foundation
import Security
import Testing

@testable import Merle

/// Notifications: the leave to show them, what they open, and the look for new mail in the background.
@MainActor
struct NoticeTests {
    private func turnOn(_ mail: Mail) async throws { try await mail.settings { try $0.setNoticesOn(on: true) } }

    /// An account of the fake server in step, with the app in front.
    private func inFront(_ notices: FakeNotices) async throws -> (Session, UInt64) {
        let mail = try Mail.forTests()
        let account = try await mail.signIn(toFake: "later")
        try await turnOn(mail)
        let session = Session(kept: .ofNobody()) { mail }
        session.notices = notices
        session.schedule = { _ in }
        await session.load()
        session.isOnScreen(true)
        try await until { session.link(of: account) == .inStep }
        return (session, account)
    }

    /// The inbox has a second email from now on. A sync that finds it while the app is in front tells nobody.
    private func write(to account: UInt64, in session: Session) async throws {
        let mail = try #require(session.list?.mail)
        let search = try #require(try await mail.search("engine", in: nil)).search
        _ = try await mail.askServer(account, for: search)
    }

    @Test func theyAreOffUntilTheSystemAllowsThem() async throws {
        let (mail, center) = (try await Mail.withSamples(5), FakeNotices(.notAsked))
        let choices = NoticeChoices(mail: mail, center: center)
        await choices.load()
        #expect(!choices.isOn && center.asked == 0)

        center.answer = .refused
        await choices.turn(on: true)
        #expect(!choices.isOn && choices.permission == .refused && center.asked == 1)
        #expect(try await mail.settings { try $0.noticeSettings().on } == false)

        // Allowed in the system's settings, and back.
        center.allowed = .allowed
        await choices.load()
        #expect(!choices.isOn && choices.permission == .allowed)
        await choices.turn(on: true)
        #expect(choices.isOn)

        // And refused there again.
        center.allowed = .refused
        let again = NoticeChoices(mail: mail, center: center)
        await again.load()
        #expect(!again.isOn && again.settings?.on == true)
        center.allowed = .allowed
        await again.load()
        await again.turn(on: false)
        #expect(!again.isOn && again.settings?.on == false)
    }

    /// The screen reads the settings again when the system's question closes.
    @Test func whatIsReadWhileTheSystemAsksDoesNotUndoTheAnswer() async throws {
        let (mail, center) = (try await Mail.withSamples(5), FakeNotices(.notAsked))
        let choices = NoticeChoices(mail: mail, center: center)
        await choices.load()
        var reading: Task<Void, Never>?
        var (isReading, isAnswered) = (false, false)
        center.looking = {
            isReading = true
            while !isAnswered { await Task.yield() }
        }
        center.asking = {
            reading = Task { await choices.load() }
            while !isReading { await Task.yield() }
        }
        await choices.turn(on: true)
        isAnswered = true
        await reading?.value
        #expect(choices.isOn && choices.permission == .allowed)
        #expect(try await mail.settings { try $0.noticeSettings().on })
    }

    @Test func whatIsChosenIsKept() async throws {
        let mail = try await Mail.withSamples(5)
        let choices = NoticeChoices(mail: mail, center: FakeNotices())
        await choices.load()
        await choices.turn(on: true)
        await choices.show(.senderOnly)
        let account = try #require(choices.settings?.accounts.first).account
        await choices.tell(of: .primary, for: account)
        await choices.setQuietHours(true)
        await choices.setQuietTimes(from: 23 * 60 + 30, to: 7 * 60)
        await choices.setQuietWeekends(true)
        let again = NoticeChoices(mail: mail, center: FakeNotices())
        await again.load()
        let kept = try #require(again.settings)
        #expect(kept == choices.settings && choices.failure == nil)
        #expect(kept.on && kept.shows == .senderOnly && kept.accounts.first?.mail == .primary && kept.quietHours && kept.quietWeekends)
        #expect(kept.quietFrom == 1410 && kept.quietTo == 420)
        await choices.setQuietTimes(from: 24 * 60, to: 0)
        #expect(choices.failure == "Pick a time of day." && choices.settings == kept, "it says why, and shows what holds")
    }

    @Test func aQuietTimeIsTheSameMinuteForThePickerAndBack() {
        for minutes: UInt16 in [0, 1, 420, 1320, 1439] { #expect(QuietTime(date: QuietTime(minutes: minutes).date).minutes == minutes) }
        #expect(QuietTime(date: Date(timeIntervalSinceReferenceDate: -60)).minutes == 1439)
    }

    @Test func whatANoticeOpensComesBackFromTheSystemAsItWas() {
        let email = NoticeEmail(folder: 3, thread: .max, message: 9)
        for target in [NoticeTarget(account: 2, email: email), NoticeTarget(account: 2)] {
            #expect(NoticeTarget(kept: target.kept as NSDictionary as! [AnyHashable: Any]) == target)
        }
        #expect(NoticeTarget(kept: [:]) == nil)
    }

    @Test func newsTakesAwayWhatWasReadBeforeItShowsWhatCame() async throws {
        let (session, _) = try await samplesInASession()
        let center = FakeNotices()
        session.notices = center
        let notice = { (id: UInt64) in
            MailNotice(id: id, account: 1, opens: NoticeEmail(folder: 1, thread: id, message: id), title: "Nora", body: "Lisbon \(id)", sound: true)
        }
        session.hear(.notices(raise: [notice(1), notice(2)], withdraw: []))
        session.hear(.notices(raise: [notice(1)], withdraw: [1]))
        #expect(center.shown.map(\.id) == ["2", "1"] && center.takenAway == ["1"])
        #expect(center.shown.last?.target == NoticeTarget(account: 1, email: NoticeEmail(folder: 1, thread: 1, message: 1)))
    }

    @Test func aCheckAfterTheAppLeftTheScreenRaisesTheNewMail() async throws {
        let center = FakeNotices()
        let (session, account) = try await inFront(center)
        #expect(center.shown.isEmpty, "the app is in front")
        session.isOnScreen(false)
        try await until { !session.isFinishing }
        try await write(to: account, in: session)
        await session.check()
        let notice = try #require(center.shown.first, "a sync that still ran would have kept it to itself")
        #expect(center.shown.count == 1 && notice.title == "Ada Lovelace" && notice.body == "The engine, letter 2")
        let email = try #require(notice.target.email)
        let folder = try #require(session.list?.folders.first { $0.id == email.folder })
        #expect(notice.target.account == account && folder.role == .inbox)
        let conversation = try await session.list?.mail.conversation(email.thread, in: folder)
        #expect(conversation?.messages.contains { $0.id == email.message } == true && conversation?.subject == "The engine, letter 2")

        await session.check()
        #expect(center.shown.count == 1, "it is told of once")

        // Read on the phone, its notice goes when the app is back.
        try await session.list?.mail.settings { try $0.markRead(folder: email.folder, message: email.message, read: true) }
        session.isOnScreen(true)
        try await until { center.shown.isEmpty }
        try await until { session.link(of: account) == .inStep }
        session.isOnScreen(false)
    }

    /// Suspended with its syncs still stopping, the app goes on with them when a check wakes it, which waits for them.
    @Test func aCheckAfterTheTimeInTheBackgroundRanOutRaisesTheNewMail() async throws {
        let (center, time) = (FakeNotices(), FakeTime())
        let (session, account) = try await inFront(center)
        session.background = time
        session.isOnScreen(false)
        time.expire()
        #expect(time.held.isEmpty)
        #expect(await session.hasStopped())
        try await write(to: account, in: session)
        await session.check()
        #expect(center.shown.map(\.body) == ["The engine, letter 2"])
    }

    @Test func aRemovedAccountTakesItsNoticesWithIt() async throws {
        let center = FakeNotices()
        let (session, account) = try await inFront(center)
        session.isOnScreen(false)
        try await until { !session.isFinishing }
        try await write(to: account, in: session)
        await session.check()
        #expect(center.shown.count == 1)
        let waiting = try #require(Raised(.queued(draft: 7), of: account))
        center.show([waiting])
        try await session.remove(account)
        #expect(center.shown.isEmpty)
    }

    @Test func aCheckAfterOneThatWasCutOffHasAnotherPlanned() async throws {
        let (session, _) = try await samplesInASession()
        let center = FakeNotices()
        session.notices = center
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        var isCutOff = false
        center.looking = { while !isCutOff { await Task.yield() } }
        let first = Task { await session.check() }
        try await until { !next.isEmpty }
        first.cancel()
        await first.value
        #expect(session.checking != nil, "it is still under way")

        next = []
        let second = Task { await session.check() }
        try await until { !next.isEmpty }
        #expect(next.count == 1 && next[0] != nil)
        isCutOff = true
        await second.value
        #expect(session.checking == nil)
    }

    @Test func mailThatCannotBeReadIsCheckedAgain() async throws {
        let failure = KeychainItem.Failure(status: errSecInteractionNotAllowed)
        let locked = Session(kept: .ofNobody()) { throw failure }
        locked.notices = FakeNotices()
        var next: [Date?] = []
        locked.schedule = { next.append($0) }
        await locked.check()
        #expect(next.count == 1 && next[0] != nil)

        let (session, _) = try await samplesInASession()
        session.schedule = { next.append($0) }
        #expect(await session.planCheck { throw failure })
        #expect(next.count == 2 && next[1] != nil)
    }

    @Test func withoutAnAccountNothingIsPlanned() async throws {
        let session = Session(kept: .ofNobody()) { try Mail.forTests() }
        session.notices = FakeNotices()
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        await session.check()
        #expect(next.last == .some(nil))
    }

    @Test func aMessagesNoticeGoesOnceItIsSentRefusedOrOpened() async throws {
        let (session, list) = try await samplesInASession()
        let center = FakeNotices()
        session.notices = center
        let account = list.accounts[0].id
        let waiting = try [7, 8, 9, 10].map { try #require(Raised(.queued(draft: $0), of: account)) }
        center.show(waiting)
        session.hear(.sent(draft: 7), of: account)
        session.hear(.notSent(draft: 8, words: "nobody"), of: account)
        session.forget(9)
        #expect(center.shown == [waiting[3]])
    }

    @Test func aNoticeOpensItsEmailOnlyWhileItIsThere() async throws {
        let list = try await samples()
        await list.show(0)
        let chosen = try #require(list.lines.lazy.compactMap(\.id.thread).first)
        let folder = try #require(list.folders.first { $0.id == chosen.folder })
        let message = try #require(try await list.mail.conversation(chosen.thread, in: folder).messages.first).id
        let email = NoticeEmail(folder: chosen.folder, thread: chosen.thread, message: message)
        #expect(await list.folder(of: email)?.id == chosen.folder)
        _ = try await list.mail.settings { try $0.trash(folder: chosen.folder, thread: chosen.thread) }
        #expect(await list.folder(of: email) == nil)
        #expect(await list.folder(of: NoticeEmail(folder: 999, thread: chosen.thread, message: message)) == nil)
    }

    @Test func aCheckStartsTheAppToo() async throws {
        let mail = try Mail.forTests()
        _ = try await mail.signIn(toFake: "later")
        try await turnOn(mail)
        let (session, center) = (Session(kept: .ofNobody()) { mail }, FakeNotices())
        session.notices = center
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        // Both ask for the mail.
        async let shown: Void = session.load()
        await session.check()
        await shown
        #expect(session.shownList != nil && next.count == 2 && next[0] != nil && next[1] != nil)
        #expect(session.shownList?.lines.isEmpty == false, "its first mail came")
    }

    @Test func nothingIsCheckedWhileTheAppIsOnScreenOrThereIsNoReason() async throws {
        let (session, list) = try await samplesInASession()
        let center = FakeNotices()
        session.notices = center
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        await session.check()
        #expect(next.last == .some(nil), "notifications are off")

        try await turnOn(list.mail)
        center.allowed = .refused
        #expect(await !session.planCheck() && next.last == .some(nil))
        center.allowed = .allowed
        #expect(await session.planCheck())
        let soon = try #require(next.last ?? nil).timeIntervalSinceNow
        #expect(soon > 0 && soon <= 15 * 60)

        session.isOnScreen(true)
        next = []
        await session.check()
        #expect(next.count == 1, "the mail wasn't looked at")
        session.isOnScreen(false)
        try await until { next.count == 2 }
    }

    @Test func aMessageThatWaitsForItsTimeIsCheckedForWithoutNotifications() async throws {
        let (session, list) = try await samplesInASession()
        session.notices = FakeNotices(.notAsked)
        var next: Date?
        session.schedule = { next = $0 }
        let composer = try await list.mail.newMessage()
        composer.typed[.to] = "nora@example.org"
        composer.subject = "Lisbon"
        let time = try #require(await SnoozeTime.toCome().first { $0.label == "Tomorrow" }).at
        await composer.send(at: time)
        #expect(await session.planCheck() && next == time)
    }

    @Test func theEndOfTheQuietHoursIsCheckedForWhenItComesSooner() async throws {
        let (session, list) = try await samplesInASession()
        session.notices = FakeNotices()
        var next: Date?
        session.schedule = { next = $0 }
        try await turnOn(list.mail)
        // They end within the next few minutes, whatever the time is.
        let clock = Calendar.current.dateComponents([.hour, .minute], from: .now)
        let now = clock.hour! * 60 + clock.minute!
        try await list.mail.settings {
            try $0.setQuietTimes(from: UInt16((now + 720) % 1440), to: UInt16((now + 5) % 1440))
            try $0.setQuietHours(on: true)
        }
        let ends = try #require(try await list.mail.settings { try $0.quietEnds(zone: TimeZone.current.identifier) })
        #expect(await session.planCheck() && next == ends && ends.timeIntervalSinceNow < 6 * 60)
    }

    @Test func whatBecameOfADueMessageIsToldWithoutItsWords() throws {
        #expect(Raised(.changed, of: 1) == nil)
        let failed = try #require(Raised(.notSent(draft: 7, words: "“Lisbon” wasn't sent: nobody has that address"), of: 1))
        #expect(failed.title == "Message not sent" && failed.body == "It's back in Drafts." && failed.target == NoticeTarget(account: 1))
        #expect(Raised(.sent(draft: 7), of: 1)?.id == failed.id, "one notification for a message")
    }
}

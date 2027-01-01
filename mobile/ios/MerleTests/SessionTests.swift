import Foundation
import Synchronization
import Testing

@testable import Merle

@MainActor
struct SessionTests {
    private func signedIn() async throws -> Session {
        let session = Session(kept: .ofNobody()) { try await Mail.withSamples(20) }
        await session.load()
        return session
    }

    @Test func aPhoneWithoutAnAccountIsWelcomed() async {
        let session = Session(kept: .ofNobody()) { try Mail.forTests() }
        await session.load()
        guard case .signedOut = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
    }

    @Test func aPhoneWithAnAccountOpensItsInbox() async throws {
        let session = try await signedIn()
        guard case .signedIn(let list) = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
        #expect(list.folder?.role == .inbox)
        #expect(!list.lines.isEmpty)
    }

    @Test func aStoreThatCannotOpenSaysWhy() async {
        let session = Session(kept: .ofNobody()) { try Mail.forTests(key: Data(count: 5)) }
        await session.load()
        guard case .failed(let reason) = session.phase else {
            Issue.record("the store opened with a short key")
            return
        }
        #expect(reason == "The key on this phone has 5 bytes instead of 32.")
    }

    /// As when it is opened before the phone was first unlocked.
    @Test func aStoreThatCouldNotOpenIsTriedAgainOnceTheAppIsInFront() async throws {
        let mail = try await Mail.withSamples(5)
        let tries = Mutex(0)
        let session = Session(kept: .ofNobody()) {
            if tries.withLock({ $0 += 1; return $0 }) == 1 { throw KeychainItem.Failure(status: errSecInteractionNotAllowed) }
            return mail
        }
        await session.load()
        guard case .failed = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
        session.isOnScreen(true)
        try await until { session.shownList != nil }
        #expect(tries.withLock { $0 } == 2)
    }

    /// The screen asks for the mail, and so does a check in the background.
    @Test func aSecondTryIsOneForAllWhoAsk() async throws {
        let mail = try await Mail.withSamples(5)
        let tries = Mutex(0)
        let session = Session(kept: .ofNobody()) {
            if tries.withLock({ $0 += 1; return $0 }) == 1 { throw KeychainItem.Failure(status: errSecInteractionNotAllowed) }
            return mail
        }
        await session.load()
        async let screen: Void = session.load()
        async let check: Void = session.load()
        _ = await (screen, check)
        #expect(session.shownList != nil && tries.withLock { $0 } == 2)
    }

    /// Whether the syncs are asked to stop before the time is over, or by its end.
    @Test(arguments: [true, false])
    func theTimeInTheBackgroundEndsAtOnceWhenTheSystemTakesItBack(isStopping: Bool) async throws {
        let session = try await signedIn()
        let (list, time) = (try #require(session.shownList), FakeTime())
        session.background = time
        session.notices = FakeNotices()
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        session.isOnScreen(true)
        // Like a sync that is slow to stop.
        let (held, letGo) = AsyncStream.makeStream(of: Void.self)
        var isHeld = false
        let holding = Task {
            try await session.alone(with: list.account.id) {
                isHeld = true
                for await _ in held {}
            }
        }
        try await until { isHeld }
        session.isOnScreen(false)
        #expect(time.held.count == 1)
        if isStopping {
            try await until { !session.isFinishing }
            #expect(time.held.count == 1, "it waits for the syncs")
        }
        time.expire()
        #expect(time.held.isEmpty, "the system would end the app")
        #expect(next.count == 1 && next[0] != nil, "nothing would look for new mail")

        // A check that wakes the app before the sync has stopped.
        var isStopped = false
        let check = Task { isStopped = await session.hasStopped() }
        try await Task.sleep(for: .milliseconds(100))
        #expect(!isStopped, "the sync would keep the new mail to itself")

        letGo.finish()
        await check.value
        #expect(isStopped)
        try await holding.value
        try await until { next.count == 2 }
        #expect(time.ended == 1)
    }

    @Test func aCheckIsPlannedEvenWithoutTimeInTheBackground() async throws {
        let session = try await signedIn()
        let time = FakeTime()
        time.isRefused = true
        session.background = time
        session.notices = FakeNotices()
        session.isOnScreen(true)
        var next: [Date?] = []
        session.schedule = { next.append($0) }
        session.isOnScreen(false)
        #expect(next.count == 1 && next[0] != nil, "nothing would look for new mail")
    }

    @Test func theLinkFollowsTheSyncsNews() async throws {
        let session = try await signedIn()
        session.hear(.inbox(stored: 200, total: 5_040))
        #expect(session.link == .gettingMail(stored: 200, total: 5_040))
        session.hear(.inStep)
        #expect(session.link == .inStep)
        session.hear(.problem(words: "put back"))
        #expect(session.link == .inStep)
        guard case .signedIn(let list) = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
        #expect(list.toast?.text == "put back")
        session.hear(.waiting(reason: "no network"))
        #expect(session.link == .waiting("no network"))
        session.hear(.refused(reason: "refused"))
        #expect(session.link == .refused("refused"))
        session.hear(.ended(reason: "broken"))
        #expect(session.link == .ended("broken"))
    }

    @Test func aMessageThatWasNotSentStaysUntilItIsSeenTo() async throws {
        let session = try await signedIn()
        session.hear(.notSent(draft: 7, words: "nobody has that address"))
        session.hear(.notSent(draft: 9, words: "too large"))
        session.hear(.problem(words: "put back"))
        #expect(session.unsent.map(\.id) == [7, 9])
        // Tried again, it comes back once.
        session.hear(.notSent(draft: 7, words: "still nobody"))
        #expect(session.unsent.map(\.reason) == ["too large", "still nobody"])
        #expect(session.forget(7) == "still nobody")
        #expect(session.unsent.map(\.id) == [9])
        // Corrected and sent some other way, it is no longer unsent.
        session.hear(.sent(draft: 9))
        #expect(session.unsent.isEmpty)
        #expect(session.forget(9) == nil)
    }

    @Test func theSyncGoesOnInTheBackgroundUntilWhatWasHandedOverIsSent() async throws {
        let session = try await signedIn()
        let list = try #require(session.shownList)
        /// Hands a message over on screen, with a sync that goes well as far as the session hears.
        func sent() async throws -> UInt64 {
            session.hear(.inStep)
            session.isOnScreen(true)
            try await until { session.link.stopped != nil }
            session.hear(.inStep)
            let composer = try await list.mail.newMessage()
            composer.typed[.to] = "nora@example.org"
            await composer.send(at: .now.addingTimeInterval(86_400), asItIs: true)
            await session.sendNow(composer.draft.id)
            return composer.draft.id
        }
        session.isOnScreen(true)
        session.isOnScreen(false)
        // There is nothing to send.
        try await until { !session.isFinishing }

        let id = try await sent()
        session.isOnScreen(false)
        session.hear(.changed)
        try await Task.sleep(for: .milliseconds(300))
        #expect(session.isFinishing)
        // What went out is no longer in the store.
        try await list.mail.deleteScheduled(id)
        session.hear(.sent(draft: id))
        try await until { !session.isFinishing }

        _ = try await sent()
        session.isOnScreen(false)
        session.isOnScreen(true)
        #expect(!session.isFinishing, "it is on screen again")
        session.isOnScreen(false)
        try await Task.sleep(for: .milliseconds(300))
        #expect(session.isFinishing)
        session.hear(.waiting(reason: "no network"))
        // It can't be sent now.
        try await until { !session.isFinishing }
    }

    @Test func aMissingPasswordAsksToSignInAgain() async throws {
        let session = try await signedIn()
        session.isOnScreen(true)
        for _ in 0..<100 where session.link == .connecting { try await Task.sleep(for: .milliseconds(50)) }
        guard case .noPassword(let reason) = session.link else {
            Issue.record("\(session.link)")
            return
        }
        #expect(reason.contains("bea@example.org"))
    }
}

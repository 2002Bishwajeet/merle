import Foundation
import Testing

@testable import Merle

@MainActor
struct SessionTests {
    private func signedIn() async throws -> Session {
        let session = Session {
            let mail = try Mail.forTests()
            try await mail.addSamples(20)
            return mail
        }
        await session.load()
        return session
    }

    @Test func aPhoneWithoutAnAccountIsWelcomed() async {
        let session = Session { try Mail.forTests() }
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
        let session = Session { try Mail.forTests(key: Data(count: 5)) }
        await session.load()
        guard case .failed(let reason) = session.phase else {
            Issue.record("the store opened with a short key")
            return
        }
        #expect(reason == "The key on this phone has 5 bytes instead of 32.")
    }

    @Test func theLinkFollowsTheSyncsNews() async throws {
        let session = try await signedIn()
        session.hear(.inbox(stored: 200, total: 5_040))
        #expect(session.link == .gettingMail(stored: 200, total: 5_040))
        session.hear(.inbox(stored: 5_040, total: 5_040))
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
        session.hear(.ended(reason: "refused", signIn: true))
        #expect(session.link == .refused("refused"))
        session.hear(.ended(reason: "broken", signIn: false))
        #expect(session.link == .ended("broken"))
    }

    @Test func aMissingPasswordAsksToSignInAgain() async throws {
        let session = try await signedIn()
        session.isOnScreen(true)
        for _ in 0..<100 where session.link == .connecting { try await Task.sleep(for: .milliseconds(50)) }
        guard case .refused(let reason) = session.link else {
            Issue.record("\(session.link)")
            return
        }
        #expect(reason.contains("bea@example.org"))
    }
}

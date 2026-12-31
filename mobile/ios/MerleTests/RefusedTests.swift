import Foundation
import Testing

@testable import Merle

/// A password the server no longer takes.
@MainActor
struct RefusedTests {
    private final class Said { var words: [String] = [] }

    private func session(_ kept: UserDefaults, _ said: Said, open: @escaping @Sendable () async throws -> Mail) async -> (Session, UInt64) {
        let session = Session(kept: kept, open: open)
        session.announce = { said.words.append($0) }
        await session.load()
        return (session, session.list?.accounts.first?.id ?? 0)
    }

    @Test func theDayOfTheFirstRefusalStaysUntilAPasswordWorks() async throws {
        let (kept, said) = (UserDefaults.ofNobody(), Said())
        let mail = try await Mail.withSamples(20)
        let (session, account) = await session(kept, said) { mail }
        #expect(session.refusal(of: account) == nil)
        session.hear(.refused(reason: "no"))
        #expect(session.refusal(of: account) == "The server refused the password today. Nothing new comes in until it's updated.")
        #expect(said.words == [session.refusal(of: account)])
        let first = try #require(session.refusals[account])
        session.hear(.refused(reason: "no"))
        #expect(session.refusals[account] == first && said.words.count == 1, "it is said once")

        let (again, _) = await self.session(kept, said) { mail }
        #expect(again.refusals == [account: first], "it is kept when the app starts again")
        again.hear(.refused(reason: "no"))
        again.hear(.waiting(reason: "no network"))
        #expect(again.refusals == [account: first] && said.words.count == 1)
        again.hear(.inStep)
        #expect(again.refusals.isEmpty && again.refusal(of: account) == nil)
        #expect(await self.session(kept, said) { mail }.0.refusals.isEmpty)
        again.hear(.refused(reason: "no"))
        #expect(said.words.count == 2, "another time it is news again")
    }

    /// Its account is gone, and the next one can get its number.
    @Test func aRefusalGoesWithTheLastAccount() async throws {
        let kept = UserDefaults.ofNobody()
        kept.set(["1": Date.now], forKey: "refused")
        let (session, _) = await session(kept, Said()) { try Mail.forTests() }
        #expect(session.refusals.isEmpty && (kept.dictionary(forKey: "refused") ?? [:]).isEmpty)
    }

    @Test func withSeveralAccountsItNamesTheOne() async throws {
        let mail = try await twoAccounts().mail
        let (session, bea) = await session(.ofNobody(), Said()) { mail }
        session.hear(.refused(reason: "no"), of: bea)
        #expect(session.refusal(of: bea) == "The server refused the password of bea@example.org today. Nothing new comes in until it's updated.")
        let other = try #require(session.list?.accounts.last).id
        #expect(session.refusal(of: other) == nil && session.link(of: other) != .refused("no"))
    }

    @Test func aDayGoneIsCalledByItsName() throws {
        let calendar = Calendar.current
        let day = { (ago: Int) in try #require(calendar.date(byAdding: .day, value: -ago, to: .now)) }
        #expect(try day(0).dayInSentence == "today")
        #expect(try day(1).dayInSentence == "yesterday")
        for ago in 2...6 { #expect(try day(ago).dayInSentence == "on \(try day(ago).formatted(.dateTime.weekday(.wide)))") }
        #expect(try day(7).dayInSentence == "on \(try day(7).longDay)", "its name is today's")
    }

    @Test func aNewPasswordIsTriedAndBringsTheMailBack() async throws {
        let mail = try Mail.forTests()
        // It takes the first password this once.
        let account = try await mail.signIn(toFake: "changed")
        let (session, _) = await session(.ofNobody(), Said()) { mail }
        session.isOnScreen(true)
        defer { session.isOnScreen(false) }
        try await until { session.refusals[account] != nil }
        await #expect(throws: MailError.self) { try await session.signInAgain(account, password: "wrong") }
        #expect(session.refusals[account] != nil, "it is still refused")
        try await session.signInAgain(account, password: "new-password")
        #expect(session.refusals.isEmpty)
        try await until { session.link(of: account) == .inStep }
    }
}

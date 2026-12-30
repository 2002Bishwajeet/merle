import Foundation
import Testing

@testable import Merle

@MainActor
struct UnsubscribeTests {
    @Test func leavingAListByMailSaysSo() async throws {
        let list = try await samples()
        let session = Session { [mail = list.mail] in mail }
        await session.load()
        guard case .signedIn(let shown) = session.phase else {
            Issue.record("\(session.phase)")
            return
        }
        let message = try #require(try await open("Two proofs of the winter poster", in: shown).newest)
        #expect(message.leaving?.way == .mail(to: "leave@vasseur.example"))
        await session.unsubscribe(from: message.id)
        #expect(shown.toast?.text == "The unsubscribe email to leave@vasseur.example is on its way.")

        let other = try #require(try await open("Invoice 218", in: shown).newest)
        #expect(other.leaving == nil)
        await session.unsubscribe(from: other.id)
        #expect(shown.toast?.text == "This email doesn't say how to unsubscribe.")
    }

    @Test func aPageIsOnlyOfferedWhenItIsSafe() async throws {
        let list = try await samples()
        var message = try #require(try await open("Invoice 218", in: list).newest)
        for (address, isOffered) in [("https://list.example/u", true), ("http://list.example/u", false), ("javascript:alert(1)", false)] {
            message.unsubscribe = UnsubscribeOffer(way: .page(address: address), question: "", button: "")
            #expect((message.leaving != nil) == isOffered, "\(address)")
        }
    }
}

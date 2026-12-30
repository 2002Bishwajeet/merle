import Foundation
import Testing

@testable import Merle

@MainActor
struct UnsubscribeTests {
    @Test func leavingAListByMailSaysSo() async throws {
        let (session, shown) = try await samplesInASession()
        let message = try #require(try await open("Two proofs of the winter poster", in: shown).newest)
        #expect(message.unsubscribe?.way == .mail(to: "leave@vasseur.example"))
        await session.unsubscribe(from: message.id)
        #expect(shown.toast?.text == "The unsubscribe email to leave@vasseur.example is on its way.")

        let other = try #require(try await open("Invoice 218", in: shown).newest)
        #expect(other.unsubscribe == nil)
        await session.unsubscribe(from: other.id)
        #expect(shown.toast?.text == "This email doesn't say how to unsubscribe.")
    }
}

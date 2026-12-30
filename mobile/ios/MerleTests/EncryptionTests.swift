import Foundation
import Testing

@testable import Merle

/// Who a message can be encrypted to, with the made-up keys: nothing goes over the network.
@MainActor
struct EncryptionTests {
    private func message(to people: String) async throws -> Composer {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = people
        composer.subject = "Lisbon"
        await composer.checkKeys()
        return composer
    }

    private func key(of email: String, in composer: Composer) -> RecipientKey? { composer.recipients.first { $0.person.email == email }?.key }

    @Test func everyRecipientIsListedWithTheirKey() async throws {
        let composer = try await message(to: "ines@example.org, nora@example.org")
        #expect(composer.recipients.map(\.person.email) == ["ines@example.org", "nora@example.org"])
        #expect(composer.recipients.map(\.key) == [.ready, .missing])
        #expect(composer.searched.isEmpty && composer.unfound.isEmpty, "nobody is asked unless it is tapped")
    }

    @Test(arguments: [KeyDecision.accepted, .checked, .rejected]) func aKeyFoundIsUsedOnceItIsAccepted(decision: KeyDecision) async throws {
        let paola = "paola@example.net"
        let composer = try await message(to: paola)
        #expect(key(of: paola, in: composer) == .missing)
        await composer.findKey(of: composer.recipients[0].person)
        #expect(composer.searched.isEmpty && composer.unfound.isEmpty)
        guard case .notInUse(let found) = key(of: paola, in: composer) else {
            Issue.record("\(String(describing: composer.recipients))")
            return
        }
        #expect(found.email == paola && found.state == .notChecked)
        await composer.decide(decision, on: found)
        #expect((key(of: paola, in: composer) == .ready) == (decision != .rejected))
        guard decision == .rejected else { return }
        // Looked for again, it isn't offered again, and that is said.
        await composer.findKey(of: composer.recipients[0].person)
        #expect(key(of: paola, in: composer) == .missing)
        #expect(composer.unfound[paola] == "Found a key for paola@example.net, but kept the one you already decided on.")
    }

    @Test func aKeyNobodyHasAndOneThatCannotBeAskedForAreToldApart() async throws {
        let composer = try await message(to: "nora@example.org, offline@example.net")
        for recipient in composer.recipients { await composer.findKey(of: recipient.person) }
        #expect(composer.unfound["nora@example.org"] == "No key found for nora@example.org.")
        #expect(composer.unfound["offline@example.net"]?.hasPrefix("Merle couldn't look for the key of offline@example.net.") == true)
        #expect(composer.problem == nil && composer.recipients.map(\.key) == [.missing, .missing])
    }

    @Test func aKeyIsLookedForOnceAtATimeAndGoesOnWithoutTheSheet() async throws {
        let composer = try await message(to: "nora@example.org")
        let nora = composer.recipients[0].person
        let search = Task.immediate { await composer.findKey(of: nora) }
        #expect(composer.searched == ["nora@example.org"])
        await composer.findKey(of: nora)
        #expect(composer.unfound.isEmpty, "the first is still looking")
        await search.value
        #expect(composer.searched.isEmpty && composer.unfound.count == 1)
    }

    @Test func whatIsToBeEncryptedNeverGoesOutInTheClear() async throws {
        let composer = try await message(to: "nora@example.org")
        await composer.encrypt(true)
        #expect(composer.state.encrypted)
        await composer.send()
        #expect(composer.ending == nil)
        #expect(composer.problem?.contains("No key for nora@example.org.") == true)
        composer.problem = nil
        await composer.send(at: .now.addingTimeInterval(3_600))
        #expect(composer.ending == nil && composer.problem != nil)
    }

    @Test func peopleAreCalledByTheirFirstName() {
        let person = { (name: String, email: String) in Person(name: name, email: email, initial: "", tint: 0) }
        #expect(person("Paola Conti", "paola@example.net").given == "Paola")
        #expect(person("nora@example.org", "nora@example.org").given == "nora@example.org")
        #expect(person("Paola Conti", "paola@example.net").domain == "example.net")
    }
}

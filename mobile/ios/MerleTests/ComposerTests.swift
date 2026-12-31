import Foundation
import SwiftUI
import Testing

@testable import Merle

@MainActor
struct ComposerTests {
    @Test func whatIsWrittenIsThereAgainWithoutClosingIt() async throws {
        let mail = try await Mail.withSamples()
        let composer = try await mail.newMessage()
        composer.subject = "Lisbon"
        composer.body = AttributedString("On Thursday 🥐")
        composer.typed[.to] = "nora@example.org"
        // Waits for the message to be kept by itself, as if the app ended right after.
        try await until { composer.state.saved != nil }
        try await Task.sleep(for: .milliseconds(500))

        let again = try await Composer(mail.draft(composer.draft.id), mail: mail)
        #expect(again.subject == "Lisbon")
        #expect(String(again.body.characters) == "On Thursday 🥐")
        #expect(again.people[.to]?.map(\.email) == ["nora@example.org"])
    }

    @Test func formattingGoesOutAndComesBackWhereItWas() throws {
        let rich = RichText(
            text: "🥐 on Thursday, see the map",
            marks: [
                Mark(start: 3, end: 14, look: .bold), Mark(start: 6, end: 14, look: .italic),
                Mark(start: 24, end: 27, look: .link(address: "https://example.org/map")),
            ]
        )
        let text = AttributedString(rich)
        #expect(RichText(text) == rich)
        let bold = text.runs.filter { $0.font.look.bold }.map { String(text[$0.range].characters) }
        #expect(bold == ["on ", "Thursday"])
    }

    @Test func theBarFormatsWhatIsChosenAndTurnsItOffAgain() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.body = AttributedString("The night train")
        composer.choose("night")
        #expect(composer.looks == Composer.Looks())
        composer.toggle(\.bold)
        composer.toggle(\.italic)
        #expect(RichText(composer.body).marks == [Mark(start: 4, end: 9, look: .bold), Mark(start: 4, end: 9, look: .italic)])
        #expect(composer.looks == Composer.Looks(bold: true, italic: true))
        composer.toggle(\.bold)
        #expect(RichText(composer.body).marks == [Mark(start: 4, end: 9, look: .italic)])

        composer.link(to: "https://example.org", words: "")
        #expect(composer.looks.link == URL(string: "https://example.org"))
        composer.unlink()
        #expect(RichText(composer.body).marks == [Mark(start: 4, end: 9, look: .italic)])
    }

    @Test func aLinkWithoutChosenTextIsWrittenOutAndEndsThere() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.body = AttributedString("See ")
        composer.selection = AttributedTextSelection(insertionPoint: composer.body.endIndex)
        composer.link(to: "https://example.org", words: "example.org")
        composer.body.replaceSelection(&composer.selection, withCharacters: " today")
        #expect(
            RichText(composer.body)
                == RichText(text: "See example.org today", marks: [Mark(start: 4, end: 15, look: .link(address: "https://example.org"))])
        )
    }

    @Test func whatIsTypedBehindALinkIsNotPartOfIt() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.body = AttributedString("See the map")
        composer.choose("map")
        composer.link(to: "https://example.org", words: "")
        composer.selection = AttributedTextSelection(insertionPoint: composer.body.endIndex)
        composer.type(" today")
        #expect(RichText(composer.body).marks == [Mark(start: 8, end: 11, look: .link(address: "https://example.org"))])
    }

    @Test func returnGoesOnWithAListAndEndsIt() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.body = AttributedString("🥐 milk")
        composer.selection = AttributedTextSelection(insertionPoint: composer.body.endIndex)
        composer.toggleList()
        #expect(String(composer.body.characters) == "• 🥐 milk")
        #expect(composer.looks.list)
        composer.type("\n")
        #expect(String(composer.body.characters) == "• 🥐 milk\n• ")
        composer.type("tea")
        composer.type("\n")
        composer.type("\n")
        composer.type("Bye")
        #expect(String(composer.body.characters) == "• 🥐 milk\n• tea\nBye")
    }

    @Test func peopleComeFromWhatIsTyped() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = "nora@example.org, mar"
        await composer.look(in: .to)
        #expect(composer.people[.to]?.map(\.email) == ["nora@example.org"])
        #expect(composer.typed[.to]?.trimmingCharacters(in: .whitespaces) == "mar")
        let marek = try #require(composer.suggestions.first { $0.person.email == "marek@example.org" })
        composer.add(marek.person, to: .to)
        #expect(composer.people[.to]?.count == 2)
        #expect(composer.typed[.to] == "")
        #expect(composer.suggestions.isEmpty)
        composer.remove(marek.person, from: .to)
        #expect(composer.people[.to]?.map(\.email) == ["nora@example.org"])
        composer.typed[.to] = "Nora@example.org, nora@example.org"
        composer.leave(.to)
        #expect(composer.people[.to]?.count == 1)
    }

    @Test func returnTakesASuggestionOnlyForWhatIsTypedNow() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = "mar"
        await composer.look(in: .to)
        #expect(!composer.suggestions.isEmpty)
        // Typed on, before the next suggestions are here.
        composer.typed[.to] = "mary"
        #expect(composer.enter(in: .to))
        #expect(composer.people[.to]?.map(\.email) == ["mary"])

        // An address stands, even when someone's goes on from it.
        composer.typed[.to] = "marek@example.or"
        await composer.look(in: .to)
        #expect(composer.suggestions.map(\.person.email) == ["marek@example.org"])
        #expect(composer.enter(in: .to))
        #expect(composer.people[.to]?.last?.email == "marek@example.or")

        composer.typed[.to] = "mar"
        await composer.look(in: .to)
        #expect(composer.enter(in: .to))
        #expect(composer.people[.to]?.last?.email == "marek@example.org")
        #expect(!composer.enter(in: .to))
    }

    @Test func whatCannotGoStaysAndSaysWhy() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.body = AttributedString("The plan is attached.")
        await composer.send()
        #expect(composer.problem != nil)
        #expect(composer.ending == nil)

        composer.problem = nil
        composer.typed[.to] = "nora@example.org"
        await composer.send()
        #expect(composer.problem == nil)
        #expect(composer.question?.contains("no subject") == true)
        #expect(composer.ending == nil)
        await composer.send(asItIs: true)
        #expect(composer.isSent)
    }

    @Test func filesGoWithIt() async throws {
        let mail = try await Mail.withSamples()
        let composer = try await mail.newMessage()
        let file = URL.temporaryDirectory.appending(path: "Passport names.pdf")
        try Data(repeating: 0x20, count: 48_000).write(to: file)
        composer.attach(file)
        await composer.attached()
        #expect(composer.state.files.map(\.name) == ["Passport names.pdf"])
        // One that can't be read is told, and the one after it still goes along.
        composer.attach(URL.temporaryDirectory.appending(path: "Gone.pdf"))
        composer.attach(file)
        await composer.attached()
        try FileManager.default.removeItem(at: file)
        #expect(composer.problem == "Merle can't read Gone.pdf. Pick it again.")
        #expect(composer.state.files.count == 2)
        await composer.close()
        #expect(composer.ending == .inDrafts)

        let again = try await Composer(mail.draft(composer.draft.id), mail: mail)
        #expect(again.state.files.map(\.size) == [48_000, 48_000])
        await again.detach(again.state.files[0])
        #expect(again.state.files.count == 1)
    }

    @Test(arguments: [true, false]) func sendingAndClosingWaitForAFileOnItsWay(sends: Bool) async throws {
        let mail = try await Mail.withSamples()
        let composer = try await mail.newMessage()
        composer.typed[.to] = "nora@example.org"
        composer.subject = "Lisbon"
        let file = URL.temporaryDirectory.appending(path: "Film \(sends).mov")
        try Data(repeating: 0x20, count: 8_000_000).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        composer.attach(file)
        #expect(composer.attaching == 1)
        if sends { await composer.send() } else { await composer.close() }
        #expect(sends ? composer.isSent : composer.ending == .inDrafts)
        #expect(composer.problem == nil)
        let again = try await Composer(mail.draft(composer.draft.id), mail: mail)
        #expect(again.state.files.map(\.size) == [8_000_000])
    }

    @Test func theFirstChoiceOfWhenToSendCounts() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = "nora@example.org"
        let file = URL.temporaryDirectory.appending(path: "Long film.mov")
        try Data(repeating: 0x20, count: 8_000_000).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        composer.attach(file)
        let now = Task.immediate { await composer.send() }
        #expect(composer.isSending)
        let later = Task.immediate { await composer.send(at: .now.addingTimeInterval(86_400)) }
        await now.value
        await later.value
        #expect(composer.question != nil)
        #expect(composer.time == nil)
        #expect(!composer.isSending)
        await composer.send(at: composer.time, asItIs: true)
        #expect(composer.isSent)
    }

    /// What is typed after Send would be on the screen, but not in the message.
    @Test func aMessageBeingSentCannotBeChanged() async throws {
        let (session, list) = try await samplesInASession()
        let composer = try await list.mail.newMessage()
        let scene = try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let root = try #require(scene.windows.first?.rootViewController)
        let screen = UIHostingController(rootView: ComposeView(composer: composer, session: session))
        root.present(screen, animated: false)
        defer { screen.dismiss(animated: false) }
        /// Whether To, Subject and Message can be typed in: the message's own view doesn't know, the one around it does.
        func canType(in view: UIView, isOpen: Bool = true) -> [Bool] {
            let isOpen = isOpen && view.isUserInteractionEnabled
            return switch view {
            case let field as UITextField: [isOpen && field.isEnabled]
            case let text as UITextView: [isOpen && text.isEditable]
            default: view.subviews.flatMap { canType(in: $0, isOpen: isOpen) }
            }
        }
        func textView(in view: UIView) -> UITextView? { view as? UITextView ?? view.subviews.lazy.compactMap(textView).first }
        func becomes(_ expected: [Bool]) async throws {
            for _ in 0..<250 where canType(in: screen.view) != expected { try await Task.sleep(for: .milliseconds(20)) }
            #expect(canType(in: screen.view) == expected)
        }
        try await becomes([true, true, true])
        let message = try #require(textView(in: screen.view))
        #expect(message.becomeFirstResponder())

        // A file that comes only once it is written.
        let file = URL.temporaryDirectory.appending(path: "\(UUID().uuidString).pdf")
        try #require(mkfifo(file.path(percentEncoded: false), 0o600) == 0)
        defer { try? FileManager.default.removeItem(at: file) }
        composer.attach(file)
        let sending = Task.immediate { await composer.send() }
        try await becomes([false, false, false])
        try await until { !message.isFirstResponder }
        try await blocking { try FileHandle(forWritingTo: file).close() }
        await sending.value
        #expect(composer.problem != nil, "nobody was written to")
        try await becomes([true, true, true])
    }

    @Test func aFileThatCannotBeAttachedStopsTheSending() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = "nora@example.org"
        composer.subject = "Lisbon"
        composer.attach(URL.temporaryDirectory.appending(path: "Gone.pdf"))
        await composer.send()
        #expect(composer.ending == nil)
        #expect(composer.problem != nil)
    }

    @Test func theFirstEndingCounts() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.typed[.to] = "nora@example.org"
        composer.subject = "Lisbon"
        // `async let` would let any of the three begin first.
        let closed = Task.immediate { await composer.close() }
        let sent = Task.immediate { await composer.send() }
        let closedAgain = Task.immediate { await composer.close() }
        for ending in [closed, sent, closedAgain] { await ending.value }
        #expect(composer.ending == .inDrafts)
        #expect(composer.problem == nil)
        // What is typed as the screen goes away is late, and nothing goes on for it.
        composer.subject = "Lisbon in March"
        try await until { composer.isResting }
    }

    @Test func whyItWasNotSentStaysWhileItIsWrittenOn() async throws {
        let composer = try await Mail.withSamples().newMessage()
        composer.refusal = "nobody has that address"
        composer.subject = "Lisbon"
        await composer.keep()
        #expect(composer.refusal == "nobody has that address")
    }

    @Test func closingWhatNobodyWroteLeavesNothingAndDiscardingDeletes() async throws {
        let mail = try await Mail.withSamples()
        let account = try #require(try await mail.accounts().first).id
        let untouched = try await mail.newMessage()
        #expect(await untouched.isBlank())
        await untouched.close()
        #expect(untouched.ending == .gone)

        let thrown = try await mail.newMessage()
        thrown.subject = "Lisbon"
        #expect(await !thrown.isBlank())
        let again = try await Composer(mail.draft(thrown.draft.id), mail: mail)
        #expect(await !again.isBlank(), "a subject alone is asked about")
        #expect(try await mail.draftsHere(account).map(\.subject) == ["Lisbon"])
        await thrown.discard()
        #expect(try await mail.draftsHere(account).isEmpty)
    }

    @Test func draftsShowTheOnesOnThisPhone() async throws {
        let mail = try await Mail.withSamples()
        let composer = try await mail.newMessage()
        composer.subject = "Lisbon"
        await composer.close()
        let list = MailList(mail: mail, account: try #require(try await mail.accounts().first))
        await list.refresh()
        #expect(list.draftsHere.isEmpty)
        await list.choose(try #require(list.folders.first { $0.role == .drafts }))
        #expect(list.draftsHere.map(\.subject) == ["Lisbon"])
    }
}

extension Composer {
    var isSent: Bool { if case .sent = ending { true } else { false } }

    func choose(_ words: String) {
        if let range = body.range(of: words) { selection = AttributedTextSelection(range: range) }
    }

    /// As the keyboard does: the screen hears of where the cursor is, and of the text once it changed.
    func type(_ characters: String) {
        endLink()
        let old = body
        body.replaceSelection(&selection, withCharacters: characters)
        continueList(from: old)
    }
}

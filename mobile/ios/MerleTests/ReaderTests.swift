import SwiftUI
import Testing

@testable import Merle

/// Which emails of a conversation are open, and until when.
@MainActor
struct ReaderTests {
    /// Six emails, of which the last is open.
    private func thread() async throws -> (MailList, Reader) {
        let list = try await samples()
        let reader = try await open("Re: Lisbon in March", in: list)
        #expect(reader.conversation?.messages.count == 6 && reader.opened.count == 1)
        return (list, reader)
    }

    @Test func anOpenedEmailIsFoldedAgainWhereItIs() async throws {
        let (_, reader) = try await thread()
        let messages = try #require(reader.conversation?.messages)
        reader.showAll()
        await reader.open(messages[2])
        #expect(reader.opened[messages[2].id] != nil)
        let listed = reader.parts.map(\.id)
        reader.fold(messages[2].id)
        #expect(reader.opened[messages[2].id] == nil)
        #expect(reader.parts.map(\.id) == listed && reader.parts[2] == .folded(messages[2]))
        await reader.open(messages[2])
        #expect(reader.opened[messages[2].id] != nil)
    }

    @Test func theOthersStayListedWhenTheFirstIsFolded() async throws {
        let (_, reader) = try await thread()
        let first = try #require(reader.conversation?.messages.first)
        #expect(reader.parts.count == 4)
        await reader.open(first)
        #expect(reader.parts.count == 6)
        reader.fold(first.id)
        #expect(reader.parts.count == 6)
    }

    /// The bar below answers it, and More prints it.
    @Test func theNewestEmailStaysOpen() async throws {
        let (_, reader) = try await thread()
        let newest = try #require(reader.newest)
        #expect(!reader.canFold(newest.id))
        reader.fold(newest.id)
        #expect(reader.newest == newest)
    }

    /// What can be done with the conversation goes by the newest email of the folder, open or not.
    @Test func whatCanBeDoneHereStaysOnceItIsFolded() async throws {
        let (list, inbox) = try await thread()
        // What came after the user's own answer in Sent isn't there.
        let reader = Reader(thread: inbox.thread, folder: try #require(list.folders.first { $0.role == .sent }), mail: list.mail)
        await reader.load()
        let here = try #require(reader.here)
        #expect(here.id != reader.newest?.id && reader.opened[here.id] == nil)
        let message = try #require(reader.conversation?.messages.first { $0.id == here.id })
        await reader.open(message)
        reader.fold(message.id)
        #expect(reader.opened[message.id] == nil && reader.here?.id == here.id)

        // Opened at that very email, as from a notice.
        let there = Reader(thread: reader.thread, folder: reader.folder, at: here.id, mail: list.mail)
        await there.load()
        #expect(there.opened[here.id] != nil)
        there.fold(here.id)
        #expect(there.here?.id == here.id)
    }

    /// Reading it again for its images or its answer ends after it was folded.
    @Test func whatComesLateDoesNotOpenAFoldedEmail() async throws {
        let (list, reader) = try await thread()
        let first = try #require(reader.conversation?.messages.first)
        let steps: [(OpenedMessage) async -> Void] = [reader.loadImages, reader.alwaysLoadImages, reader.readAgain]
        for step in steps {
            await reader.open(first)
            let message = try #require(reader.opened[first.id])
            let held = await hold(list.mail, for: 0.3)
            let late = Task { await step(message) }
            try await Task.sleep(for: .milliseconds(50))
            reader.fold(first.id)
            await held.value
            await late.value
            #expect(reader.opened[first.id] == nil && reader.failure == nil)
        }
    }

    /// Another screen over it, and back.
    @Test func theReaderIsShownAgainWhenItComesBack() async throws {
        let (list, reader) = try await thread()
        let window = UIWindow(windowScene: try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene))
        let view = ReaderView(reader: reader, list: list, session: Session(kept: .ofNobody())) { _, _ in }
        let screens = UINavigationController(rootViewController: UIHostingController(rootView: view))
        window.rootViewController = screens
        window.isHidden = false
        defer { window.isHidden = true }
        // Once its page is up it counts as shown.
        try await Task.sleep(for: .milliseconds(500))
        screens.pushViewController(UIViewController(), animated: false)
        try await until { !reader.isShown }
        screens.popViewController(animated: false)
        try await until { reader.isShown }
    }
}

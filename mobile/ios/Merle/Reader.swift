import Foundation
import Observation

/// A conversation being read: which of its emails are open, and what they say.
@MainActor @Observable
final class Reader {
    nonisolated static let opensAtOnce = 5

    let thread: UInt64
    let folder: Folder
    private(set) var conversation: Conversation?
    private(set) var opened: [UInt64: OpenedMessage] = [:]
    private(set) var showsAll = false
    private(set) var failure: String?
    private let mail: Mail

    enum Part: Equatable, Identifiable {
        case folded(MessageSummary)
        case more(Int)
        case open(OpenedMessage)

        var id: UInt64 {
            switch self {
            case .folded(let message): message.id
            case .more: 0
            case .open(let message): message.id
            }
        }
    }

    init(thread: UInt64, folder: Folder, mail: Mail) {
        self.thread = thread
        self.folder = folder
        self.mail = mail
    }

    /// The emails from top to bottom. Of four or more folded ones above the first open one, only the first and
    /// the last show.
    var parts: [Part] {
        let messages = conversation?.messages ?? []
        let parts = messages.map { message in opened[message.id].map(Part.open) ?? .folded(message) }
        let folded = messages.prefix { opened[$0.id] == nil }.count
        guard !showsAll, folded >= 4, folded < messages.count else { return parts }
        return [parts[0], .more(folded - 2)] + parts[(folded - 1)...]
    }

    var newest: OpenedMessage? { conversation?.messages.last.flatMap { opened[$0.id] } }

    /// The emails a conversation opens with: the newest, and of the unread ones as many as fit in memory.
    nonisolated static func first(of messages: [MessageSummary]) -> [MessageSummary] {
        messages.dropLast().filter(\.unread).suffix(opensAtOnce - 1) + messages.suffix(1)
    }

    /// Opens the newest email and the newest unread ones, which are then read.
    func load() async {
        guard conversation == nil else { return }
        await attempt {
            let conversation = try await mail.conversation(thread, in: folder)
            for message in Self.first(of: conversation.messages) { try await show(message) }
            self.conversation = conversation
        }
    }

    func open(_ message: MessageSummary) async {
        await attempt { try await show(message) }
    }

    private func show(_ message: MessageSummary) async throws {
        opened[message.id] = try await mail.open(message.id)
        if message.unread { try await mail.mark(message, read: true) }
    }

    func showAll() { showsAll = true }

    func loadImages(of message: OpenedMessage) async {
        await attempt { opened[message.id] = try await mail.open(message.id, loadingImages: true) }
    }

    func alwaysLoadImages(of message: OpenedMessage) async {
        await attempt {
            try await mail.alwaysLoadImages(from: message.sender.email)
            try await reopen()
        }
    }

    /// Records the decision and reads every open email again, as it changes what their signatures are worth.
    func decide(_ decision: KeyDecision, on key: SenderKey) async {
        await attempt { try await mail.decide(decision, on: key) }
        let refused = failure
        await attempt { try await reopen() }
        failure = refused ?? failure
    }

    private func reopen() async throws {
        for (id, message) in opened { opened[id] = try await mail.open(id, loadingImages: message.images == .loaded) }
    }

    func star() async {
        guard let starred = conversation?.starred else { return }
        conversation?.starred = !starred
        await attempt { try await mail.star(thread, in: folder, !starred) }
        if failure != nil { conversation?.starred = starred }
    }

    func markUnread() async {
        guard let newest = conversation?.messages.last(where: { $0.folder == folder.id }) else { return }
        await attempt { try await mail.mark(newest, read: false) }
    }

    private func attempt(_ work: () async throws -> Void) async {
        failure = nil
        do { try await work() } catch { failure = error.words }
    }
}

import Foundation
import Observation

/// A conversation being read: which of its emails are open, and what they say.
@MainActor @Observable
final class Reader {
    let thread: UInt64
    let folder: Folder
    private(set) var conversation: Conversation?
    private(set) var opened: [UInt64: OpenedMessage] = [:]
    /// Those whose text is on its way.
    private(set) var fetching: Set<UInt64> = []
    private(set) var showsAll = false
    /// Whether it is on screen: a text that arrives after it left hasn't been read.
    var isShown = true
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

    /// Opens the emails the conversation opens with. Those on this phone show at once, before the rest is fetched.
    func load() async {
        guard conversation == nil else { return }
        await attempt {
            let conversation = try await mail.conversation(thread, in: folder)
            let messages = conversation.messages.filter { conversation.opens.contains($0.id) }
            for message in messages { try await show(message) }
            self.conversation = conversation
            for message in messages { try await fetch(message) }
        }
    }

    func open(_ message: MessageSummary) async {
        await attempt {
            try await show(message)
            try await fetch(message)
        }
    }

    /// Opens what is on this phone of `message`, which is read once its text is here.
    private func show(_ message: MessageSummary) async throws {
        let shown = try await mail.open(message.id)
        opened[message.id] = shown
        if message.unread, isShown, shown.body != .notDownloaded { try await mail.mark(message, read: true) }
    }

    private func fetch(_ message: MessageSummary) async throws {
        guard opened[message.id]?.body == .notDownloaded, !fetching.contains(message.id) else { return }
        fetching.insert(message.id)
        defer { fetching.remove(message.id) }
        if try await mail.download(message.id, of: folder.account) {
            try await show(message)
        } else {
            let email = try await mail.accounts().first { $0.id == folder.account }?.person.email ?? ""
            failure = String(localized: "This phone no longer has the password of \(email).")
        }
    }

    /// Tries again to get the text of an open email.
    func fetchAgain(_ id: UInt64) async {
        guard let message = conversation?.messages.first(where: { $0.id == id }) else { return }
        await attempt { try await fetch(message) }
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

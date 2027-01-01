import Foundation
import Observation

/// A conversation being read: which of its emails are open, and what they say.
@MainActor @Observable
final class Reader {
    let thread: UInt64
    let folder: Folder
    /// The email it was opened at, which opens besides those the conversation opens with.
    let message: UInt64?
    private(set) var conversation: Conversation?
    private(set) var opened: [UInt64: OpenedMessage] = [:]
    /// Those whose text is on its way.
    private(set) var fetching: Set<UInt64> = []
    private(set) var showsAll = false
    /// Whether it is on screen: a text that arrives after it left hasn't been read.
    var isShown = true
    private(set) var failure: String?
    let files: Files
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

    init(thread: UInt64, folder: Folder, at message: UInt64? = nil, mail: Mail) {
        self.thread = thread
        self.folder = folder
        self.message = message
        self.mail = mail
        files = Files(mail: mail, account: folder.account)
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

    var chosen: Chosen { Chosen(folder: folder.id, thread: thread) }

    var newest: OpenedMessage? { conversation?.messages.last.flatMap { opened[$0.id] } }

    /// The newest email in this folder, which says what can be done with the conversation here. The user's own answer
    /// in Sent can be newer, and then this one can be folded.
    var here: OpenedMessage? { newestHere.flatMap { opened[$0.id] } ?? foldedHere }
    private var foldedHere: OpenedMessage?

    /// Opens the emails the conversation opens with. Those on this phone show at once, before the rest is fetched.
    func load() async {
        guard conversation == nil else { return }
        await attempt {
            let conversation = try await mail.conversation(thread, in: folder)
            let messages = conversation.messages.filter { conversation.opens.contains($0.id) || $0.id == message }
            for message in messages { try await show(message) }
            self.conversation = conversation
            if let newestHere, opened[newestHere.id] == nil { foldedHere = try await mail.open(newestHere.id) }
            for message in messages { try await fetch(message) }
        }
    }

    func open(_ message: MessageSummary) async {
        await attempt {
            try await show(message)
            try await fetch(message)
        }
    }

    /// The newest stays open: it is the one that is answered and printed.
    func canFold(_ message: UInt64) -> Bool { message != conversation?.messages.last?.id }

    /// Folds an open email, which lets go of its page. What is listed stays so.
    func fold(_ message: UInt64) {
        guard canFold(message) else { return }
        if message == newestHere?.id { foldedHere = opened[message] }
        opened[message] = nil
        showsAll = true
    }

    /// Opens what is on this phone of `message`.
    private func show(_ message: MessageSummary) async throws {
        opened[message.id] = try await mail.open(message.id)
        try await read(message)
    }

    /// It is read once its text is here.
    private func read(_ message: MessageSummary) async throws {
        guard message.unread, isShown, let body = opened[message.id]?.body, body != .notDownloaded else { return }
        try await mail.mark(message, read: true)
    }

    /// Opens an open email anew, unless it is folded meanwhile.
    private func reopen(_ id: UInt64, loadingImages: Bool = false) async throws {
        let message = try await mail.open(id, loadingImages: loadingImages)
        if opened[id] != nil { opened[id] = message }
    }

    private func fetch(_ message: MessageSummary) async throws {
        guard opened[message.id]?.body == .notDownloaded, !fetching.contains(message.id) else { return }
        fetching.insert(message.id)
        defer { fetching.remove(message.id) }
        try await mail.download(message.id, of: folder.account)
        try await reopen(message.id)
        try await read(message)
    }

    /// Tries again to get the text of an open email.
    func fetchAgain(_ id: UInt64) async {
        guard let message = conversation?.messages.first(where: { $0.id == id }) else { return }
        await attempt { try await fetch(message) }
    }

    func showAll() { showsAll = true }

    func loadImages(of message: OpenedMessage) async {
        await attempt { try await reopen(message.id, loadingImages: true) }
    }

    func alwaysLoadImages(of message: OpenedMessage) async {
        await attempt {
            try await mail.alwaysLoadImages(from: message.sender.email)
            try await reopenAll()
        }
    }

    /// Records the decision and reads every open email again, as it changes what their signatures are worth.
    func decide(_ decision: KeyDecision, on key: SenderKey) async {
        await attempt { try await mail.decide(decision, on: key) }
        let refused = failure
        await attempt { try await reopenAll() }
        failure = refused ?? failure
    }

    private func reopenAll() async throws {
        for (id, message) in opened { try await reopen(id, loadingImages: message.images == .loaded) }
    }

    func star() async {
        guard let starred = conversation?.starred else { return }
        conversation?.starred = !starred
        await attempt { try await mail.star(thread, in: folder, !starred) }
        if failure != nil { conversation?.starred = starred }
    }

    var canMarkUnread: Bool { newestHere != nil }
    private var newestHere: MessageSummary? { conversation?.messages.last { $0.folder == folder.id } }

    func markUnread() async {
        guard let newestHere else { return }
        await attempt { try await mail.mark(newestHere, read: false) }
    }

    /// Gets `file`, after which it is on this phone.
    func get(_ file: AttachedFile, of message: OpenedMessage, to purpose: Files.Purpose) async {
        await files.get(Files.Place(message: message.id, file: file.id), named: file.name, to: purpose)
        if !file.here { await readAgain(message) }
    }

    /// Reads an open email again after something of it changed.
    func readAgain(_ message: OpenedMessage) async {
        await attempt { try await reopen(message.id, loadingImages: message.images == .loaded) }
    }

    private func attempt(_ work: () async throws -> Void) async {
        failure = nil
        do { try await work() } catch { failure = error.words }
    }
}

import Foundation
import Observation

/// Searching the mail: what is typed, where it is looked for, what it finds, and the last searches.
@MainActor @Observable
final class Search {
    enum Scope {
        case everywhere, folder
    }

    /// How long the typing rests before the phone is searched, and how much longer before a server is asked, as
    /// each time signs in to it anew.
    nonisolated static let pause = Duration.milliseconds(200)
    nonisolated static let serverPause = Duration.milliseconds(600)

    var isOpen = false { didSet { if isOpen != oldValue { isOpen ? begin() : end() } } }
    var text = "" { didSet { if text != oldValue { look() } } }
    var scope = Scope.everywhere { didSet { if scope != oldValue { look() } } }
    /// The one the list shows.
    var folder: Folder?
    private(set) var recent: [String] = []
    /// The search on screen, which is stopped once another takes its place.
    private(set) var found: Found? { didSet { if found !== oldValue { oldValue?.stop() } } }
    private(set) var failure: String?

    private let mail: Mail
    private var looking: Task<Void, Never>?

    init(mail: Mail) { self.mail = mail }

    private func begin() {
        Task { await attempt { recent = try await mail.recentSearches() } }
    }

    private func end() {
        text = ""
        scope = .everywhere
    }

    private var typed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var place: UInt64? { scope == .folder ? folder?.id : nil }

    /// Whether `found` is what is asked for now.
    private var isFound: Bool { found.map { $0.text == typed && $0.folder == place } ?? false }

    private func look() {
        looking?.cancel()
        guard !typed.isEmpty else { return found = nil }
        looking = Task {
            do {
                try await Task.sleep(for: Self.pause)
                await find()
                try await Task.sleep(for: Self.serverPause)
                if isFound { found?.begin() }
            } catch {}
        }
    }

    private func find() async {
        if isFound { return }
        let (text, folder) = (typed, place)
        await attempt {
            let answer = try await mail.search(text, in: folder)
            // Something else was typed meanwhile, or the search was left. Or it is found already, as when Search was
            // pressed the moment the typing had rested: that one asks the servers.
            guard text == typed, folder == place, !isFound else { return }
            found = answer.map { Found($0.search, $0.results, text: text, folder: folder, mail: mail) }
        }
    }

    /// Search was pressed: what is typed is meant, and no longer waits.
    func submit() async {
        looking?.cancel()
        guard !typed.isEmpty else { return }
        await find()
        // Not after more was typed meanwhile, or when it couldn't be searched for: the one before is still there.
        guard isFound else { return }
        found?.begin()
        await remember()
    }

    func run(_ recent: String) async {
        text = recent
        await submit()
    }

    /// Puts the search on screen first among the last ones.
    func remember() async {
        guard let found else { return }
        await attempt { recent = try await mail.remember(found.search) }
    }

    func forget(_ search: String) async {
        await attempt { recent = try await mail.forgetSearch(search) }
    }

    func forgetAll() async {
        await attempt { recent = try await mail.forgetSearches() }
    }

    private func attempt(_ work: () async throws -> Void) async {
        failure = nil
        do { try await work() } catch { failure = error.words }
    }
}

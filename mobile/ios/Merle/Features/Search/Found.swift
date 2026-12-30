import Foundation
import Observation

/// One search and what it has found so far. Another search has a `Found` of its own, so an answer that comes late
/// never lands in it.
@MainActor @Observable
final class Found {
    /// How near the end of the list the servers are asked for more.
    nonisolated static let nearEnd = 10

    let search: MailSearch
    let text: String
    /// The only folder searched.
    let folder: UInt64?
    private(set) var results: SearchResults
    private(set) var rows: [UInt64: FoundEmail] = [:]
    /// Those deleted since, or moved out of the folder searched.
    private(set) var gone: Set<UInt64> = []
    /// The accounts whose server is being asked, and why others couldn't be.
    private(set) var asking: Set<UInt64> = []
    private(set) var refusals: [UInt64: String] = [:]
    /// Whether a server has answered.
    private(set) var isAnswered = false
    private(set) var failure: String?

    /// How many the phone had.
    private let here: Int
    private let mail: Mail
    private var loading: Set<UInt64> = []
    private var hasBegun = false

    init(_ search: MailSearch, _ results: SearchResults, text: String, folder: UInt64?, mail: Mail) {
        (self.search, self.results, self.text, self.folder, self.mail) = (search, results, text, folder, mail)
        here = results.ids.count
    }

    /// The rows from top to bottom. More come only below them.
    var ids: [UInt64] { gone.isEmpty ? results.ids : results.ids.filter { !gone.contains($0) } }

    var countHere: Int { results.ids.prefix(here).count { !gone.contains($0) } }
    var countAdded: Int { results.ids.dropFirst(here).count { !gone.contains($0) } }

    /// Loads the rows around that of `id`, lets go of those far from it, and near the end asks the servers for more.
    func show(_ id: UInt64) async {
        let ids = ids
        guard let position = ids.firstIndex(of: id) else { return }
        if hasBegun, position >= ids.count - Self.nearEnd { ask() }
        let first = position / MailList.page * MailList.page
        let wanted = ids[(first..<first + MailList.page).clamped(to: ids.indices)].filter { rows[$0] == nil && !loading.contains($0) }
        guard !wanted.isEmpty else { return }
        loading.formUnion(wanted)
        defer { loading.subtract(wanted) }
        await read(wanted)
        if rows.count > 2 * MailList.kept {
            let near = Set(ids[(position - MailList.kept..<position + MailList.kept).clamped(to: ids.indices)])
            rows = rows.filter { near.contains($0.key) }
        }
    }

    /// Reads the rows held again: mail changed, and one that only the server had may open now.
    func refresh() async { await read(Array(rows.keys) + gone) }

    private func read(_ ids: [UInt64]) async {
        guard !ids.isEmpty else { return }
        do {
            let read = try await mail.rows(ids, of: search)
            failure = nil
            gone = gone.union(ids).subtracting(read.map(\.id))
            for id in ids { rows[id] = nil }
            for row in read { rows[row.id] = row }
        } catch {
            failure = error.words
        }
    }

    // MARK: The servers

    /// Asks every server the first time.
    func begin() {
        guard !hasBegun else { return }
        hasBegun = true
        ask()
    }

    /// Asks again those that couldn't be asked.
    func askAgain() {
        refusals = [:]
        ask()
    }

    private func ask() {
        for account in results.unfinished where !asking.contains(account) && refusals[account] == nil {
            asking.insert(account)
            Task {
                do {
                    take(try await mail.askServer(account, for: search))
                    isAnswered = true
                } catch {
                    refusals[account] = error.words
                }
                asking.remove(account)
            }
        }
    }

    /// Takes in what one server's answer left the search at: another's may have come before it.
    private func take(_ now: SearchResults) {
        if now.ids.count > results.ids.count { results.ids = now.ids }
        results.unfinished.removeAll { !now.unfinished.contains($0) }
    }

    func stop() { search.stop() }
}

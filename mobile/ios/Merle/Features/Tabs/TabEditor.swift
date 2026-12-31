import Foundation
import Observation

/// One tab of the Inbox: its name, whether it learns, and for one of the user's own the rules that send mail to it.
@MainActor @Observable
final class TabEditor {
    /// What a rule goes by.
    enum Field: CaseIterable { case from, subject, list }

    /// How long the typing rests before the Inbox is asked.
    nonisolated static let pause = Duration.milliseconds(300)

    let id: String
    private(set) var settings: TabSettings?
    /// The rule being typed in each field, which isn't kept yet.
    var typed: [Field: String] = [:] {
        didSet {
            guard typed != oldValue else { return }
            for field in Field.allCases where typed[field] != oldValue[field] { refusals[field] = nil }
            count()
        }
    }
    private(set) var refusals: [Field: String] = [:]
    /// How many conversations of the Inbox its rules take, with those being typed.
    private(set) var belonging: UInt64?
    private let list: MailList
    private var mail: Mail { list.mail }
    /// Asks how many conversations rules take.
    @ObservationIgnored var ask: ([MailRule]) async throws -> UInt64
    @ObservationIgnored private var counting: Task<Void, Never>?
    @ObservationIgnored private var last: Task<Void, Never>?

    init(_ id: String, list: MailList) {
        self.id = id
        self.list = list
        ask = { try await list.mail.count(in: id, with: $0) }
    }

    func load() async {
        await attempt {
            guard let settings = try await mail.tabSettings().first(where: { $0.id == id }) else { return }
            let isNew = settings.rules != self.settings?.rules || settings.conversations != self.settings?.conversations
            self.settings = settings
            if isNew { count() }
        }
    }

    func rename(to name: String) async throws {
        try await mail.renameTab(id, to: name)
        await list.refresh()
        await load()
    }

    func learn(_ learns: Bool) async {
        settings?.learns = learns
        await attempt { try await mail.learn(learns, in: id) }
        await load()
    }

    // MARK: Rules

    /// Keeps what is typed in `field` as a rule.
    func add(to field: Field) async {
        guard rule(in: field) != nil else { return }
        await edit { [self] rules in
            guard let rule = rule(in: field) else { return }
            let words = typed[field]
            do {
                try await mail.setRules(rules + [rule], of: id)
                if typed[field] == words { typed[field] = nil }
            } catch {
                if typed[field] == words { refusals[field] = error.words }
            }
        }
    }

    func remove(_ rule: MailRule) async {
        await edit { [self] rules in
            await attempt { try await mail.setRules(rules.filter { $0 != rule }, of: id) }
        }
    }

    /// One edit after the other: leaving a field to remove a rule keeps what was typed in it first.
    private func edit(_ work: @escaping ([MailRule]) async -> Void) async {
        let before = last
        let task = Task {
            await before?.value
            guard let settings else { return }
            await work(settings.rules)
            await load()
            await list.refresh()
        }
        last = task
        await task.value
    }

    private func rule(in field: Field) -> MailRule? {
        let words = (typed[field] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return nil }
        return switch field {
        case .from: .from(address: words, name: nil)
        case .subject: .subject(words: words)
        case .list: .list(list: words)
        }
    }

    /// Asks how many belong here once the typing rests. The answer to what was asked before is of no use then.
    private func count() {
        counting?.cancel()
        guard let settings, settings.own else { return }
        let rules = settings.rules + Field.allCases.compactMap(rule)
        counting = Task {
            do {
                if belonging != nil { try await Task.sleep(for: Self.pause) }
                let count = try await ask(rules)
                if !Task.isCancelled { belonging = count }
            } catch {}
        }
    }

    /// Deletes it, with Undo in the toast over the mail.
    func delete() async {
        await list.attempt(String(localized: "“\(settings?.name ?? "")” deleted")) { try await mail.deleteTab(id) }
    }

    private func attempt(_ work: () async throws -> Void) async {
        do { try await work() } catch { list.toast = Toast(text: error.words) }
    }
}

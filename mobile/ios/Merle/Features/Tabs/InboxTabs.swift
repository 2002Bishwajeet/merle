import Foundation
import Observation

/// The tabs over the Inbox, as they can be changed. Primary is always the first.
@MainActor @Observable
final class InboxTabs {
    private(set) var all: [TabSettings] = []
    private let list: MailList
    /// Changes under way: what was read before them is old.
    @ObservationIgnored private var changing = 0

    init(list: MailList) { self.list = list }

    func load() async {
        do {
            let all = try await list.mail.tabSettings()
            if changing == 0 { self.all = all }
        } catch {
            list.toast = Toast(text: error.words)
        }
    }

    /// Makes a tab called `name` and gives its id.
    func add(_ name: String) async throws -> String {
        let id = try await list.mail.addTab(name)
        await list.refresh()
        return id
    }

    func hide(_ tab: TabSettings, _ hidden: Bool) async {
        if let place = place(of: tab.id) { all[place].hidden = hidden }
        await change { try await $0.hideTab(tab.id, hidden) }
    }

    /// Whether `tab` can go `steps` further down.
    func canMove(_ tab: String, by steps: Int) -> Bool {
        guard let from = place(of: tab), from > 0 else { return false }
        return all.indices.dropFirst().contains(from + steps)
    }

    /// Moves `tab` to `place`, counted from Primary's 0, and gives where it now stands: "Choir, 2 of 6". Nil when it
    /// didn't move.
    @discardableResult
    func move(_ tab: String, to place: Int) async -> String? {
        guard let from = self.place(of: tab), from > 0 else { return nil }
        let place = min(max(place, 1), all.count - 1)
        guard place != from else { return nil }
        let moved = all.remove(at: from)
        all.insert(moved, at: place)
        let words = String(localized: "\(moved.name), \(place + 1) of \(all.count)")
        return await change { try await $0.moveTab(tab, to: place) } ? words : nil
    }

    func move(_ tab: String, by steps: Int) async -> String? {
        guard let from = place(of: tab) else { return nil }
        return await move(tab, to: from + steps)
    }

    private func place(of tab: String) -> Int? { all.firstIndex { $0.id == tab } }

    /// Whether `work` was done.
    @discardableResult
    private func change(_ work: (Mail) async throws -> Void) async -> Bool {
        changing += 1
        var isDone = true
        do {
            try await work(list.mail)
        } catch {
            list.toast = Toast(text: error.words)
            isDone = false
        }
        changing -= 1
        await list.refresh()
        await load()
        return isDone
    }
}

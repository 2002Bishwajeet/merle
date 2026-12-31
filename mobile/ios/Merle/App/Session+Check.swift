import Foundation

/// Looking for new mail while the app is in the background.
extension Session {
    /// Looks once, and shows what came. It returns when the system ends its time; what is under way then is told of when
    /// the app goes on.
    func check() async {
        // First of all: this one can be cut off, join one that was, or not get to the mail.
        schedule(soon)
        let work = checking ?? Task {
            await look()
            checking = nil
        }
        checking = work
        await work.valueUnlessCancelled()
    }

    private func look() async {
        await load()
        // Without an account there is nothing to look for.
        if case .signedOut = phase { schedule(nil) }
        guard await hasStopped(), await planCheck(), let mail = list?.mail else { return }
        let isTold = (try? await mail.settings { try $0.noticeSettings().on }) == true
        await withTaskGroup { looks in
            for account in list?.accounts ?? [] {
                looks.addTask { [weak self] in
                    // What went wrong is said by the sync, once the app is opened.
                    guard let checked = try? await mail.check(account.id) else { return }
                    await self?.show(checked, of: account.id, isTold: isTold)
                }
            }
        }
        await list?.refresh()
    }

    private func show(_ checked: Checked, of account: UInt64, isTold: Bool) {
        // Before anything else: Rust tells of each once.
        notices.takeAway(checked.withdraw.map(String.init))
        notices.show(checked.raise.map(Raised.init))
        checked.sending.forEach { hear($0, of: account) }
        // Hearing of one takes away what was said of it before.
        if isTold { notices.show(checked.sending.compactMap { Raised($0, of: account) }) }
    }

    /// Has the system start the next check, and says whether one is needed: for notifications, or for a message that
    /// waits to be sent.
    @discardableResult
    func planCheck() async -> Bool {
        guard let mail = list?.mail else { return false }
        let mayShow = await notices.permission() == .allowed
        return await planCheck { [soon] in
            try await mail.settings { store in
                var times = try store.scheduled().map { group in
                    if case .at(let time) = group.leaving, time > .now { time } else { soon }
                }
                if mayShow, try store.noticeSettings().on {
                    times += [soon, try store.quietEnds(zone: TimeZone.current.identifier)].compactMap(\.self)
                }
                return times.min()
            }
        }
    }

    /// Mail that can't be read now may still have something to tell or to send.
    func planCheck(at time: () async throws -> Date?) async -> Bool {
        let next: Date?
        do { next = try await time() } catch { next = soon }
        schedule(next)
        return next != nil
    }

    private var soon: Date { .now.addingTimeInterval(15 * 60) }
}

extension Task where Success == Void, Failure == Never {
    /// Waits for it, but no longer than the task that asks goes on.
    func valueUnlessCancelled() async {
        let (ended, end) = AsyncStream.makeStream(of: Void.self)
        Task {
            await value
            end.finish()
        }
        for await _ in ended {}
    }
}

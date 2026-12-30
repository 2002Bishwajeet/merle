import Observation
import UIKit

/// Whose mail is on this phone, and the sync that keeps it coming while the app is on screen. It outlives every
/// screen: the ones that need mail get it from here.
@MainActor @Observable
final class Session {
    enum Phase {
        case opening
        case failed(String)
        case signedOut(SignIn)
        case signedIn(MailList)
    }

    enum Link: Equatable {
        case connecting
        case gettingMail(stored: UInt64, total: UInt64)
        case inStep
        /// No connection; the sync tries again by itself.
        case waiting(String)
        /// The server refused the password.
        case refused(String)
        case ended(String)
    }

    struct Unsent: Identifiable, Equatable {
        /// The draft it is again.
        let id: UInt64
        let reason: String
    }

    private(set) var phase = Phase.opening
    private(set) var link = Link.connecting
    /// Messages that came back, until they are opened.
    private(set) var unsent: [Unsent] = []
    private var list: MailList?
    private var isOnScreen = false
    /// Messages handed over that no server has taken or refused yet.
    private var handed: Set<UInt64> = []
    /// The time the system gives the sync to send them after the app left the screen.
    private var finishing = UIBackgroundTaskIdentifier.invalid
    private var syncing: Task<Void, Never>?
    private var reading: Task<Void, Never>?
    private var isStale = false
    private let open: @Sendable () async throws -> Mail

    init(open: @escaping @Sendable () async throws -> Mail = Mail.onThisPhone) {
        self.open = open
    }

    func load() async {
        guard list == nil, case .opening = phase else { return }
        do {
            let mail = try await open()
            if try await begin(mail) {
                openInbox()
            } else {
                phase = .signedOut(SignIn(mail: mail) { [weak self] in _ = try await self?.begin(mail) })
            }
        } catch {
            phase = .failed(error.words)
        }
    }

    /// Reads whose mail this is and starts its sync; false without an account.
    private func begin(_ mail: Mail) async throws -> Bool {
        guard let account = try await mail.accounts().first else { return false }
        let list = MailList(mail: mail, account: account)
        self.list = list
        await list.refresh()
        restart()
        return true
    }

    func openInbox() {
        if let list { phase = .signedIn(list) }
    }

    func signInAgain(password: String) async throws {
        guard let list else { return }
        try await list.mail.signIn(again: list.account.id, password: password)
        restart()
    }

    // MARK: Sync

    func isOnScreen(_ isOnScreen: Bool) {
        guard isOnScreen != self.isOnScreen else { return }
        self.isOnScreen = isOnScreen
        if isOnScreen, isFinishing { return finish() }
        if !isOnScreen, isSending {
            finishing = UIApplication.shared.beginBackgroundTask { [weak self] in self?.finish() }
            if isFinishing { return }
        }
        restart()
    }

    /// The message `draft` waits to be sent, which goes on when the app leaves the screen.
    func handedOver(_ draft: UInt64) { handed.insert(draft) }

    var isFinishing: Bool { finishing != .invalid }

    private var isSending: Bool {
        switch link {
        case .waiting, .refused, .ended: false
        case .connecting, .gettingMail, .inStep: !handed.isEmpty
        }
    }

    /// Ends the time in the background, and the sync with it unless the app is on screen again.
    private func finish() {
        guard isFinishing else { return }
        let time = finishing
        finishing = .invalid
        if !isOnScreen { restart() }
        let stopping = isOnScreen ? nil : syncing
        Task {
            await stopping?.value
            UIApplication.shared.endBackgroundTask(time)
        }
    }

    /// Checks for new mail, and starts a sync that ended again.
    func checkNow() async {
        guard let list else { return }
        if case .ended = link { restart() } else { await list.mail.checkNow() }
        await list.refresh()
    }

    /// Ends the running sync, then starts another while the app is on screen: two never write at once.
    private func restart() {
        let last = syncing
        last?.cancel()
        syncing = Task {
            await last?.value
            guard isOnScreen, !Task.isCancelled, let list else { return }
            link = .connecting
            do {
                try await list.mail.sync(list.account.id, hear: hear)
            } catch MailError.NoPassword(let words) {
                link = .refused(words)
            } catch {
                link = .ended(error.words)
            }
        }
    }

    func hear(_ news: SyncNews) {
        switch news {
        case .inbox(let stored, let total):
            link = .gettingMail(stored: stored, total: total)
            readAgain()
        case .changed: readAgain()
        case .inStep:
            link = .inStep
            readAgain()
        case .problem(let words): list?.toast = Toast(text: words)
        case .sent(let draft):
            handed.remove(draft)
            forget(draft)
            list?.toast = Toast(text: String(localized: "Sent"))
            readAgain()
        case .notSent(let draft, let words):
            handed.remove(draft)
            forget(draft)
            unsent.append(Unsent(id: draft, reason: words))
            readAgain()
        case .waiting(let reason): link = .waiting(reason)
        case .refused(let reason): link = .refused(reason)
        case .ended(let reason): link = .ended(reason)
        }
        if !isSending { finish() }
    }

    /// The message `draft` is being seen to: why it wasn't sent, if it wasn't.
    @discardableResult
    func forget(_ draft: UInt64) -> String? {
        guard let place = unsent.firstIndex(where: { $0.id == draft }) else { return nil }
        return unsent.remove(at: place).reason
    }

    /// Reads the list again, a few times a second at most: a first sync changes it with every message.
    private func readAgain() {
        isStale = true
        guard reading == nil else { return }
        reading = Task {
            while isStale {
                isStale = false
                await list?.refresh()
                try? await Task.sleep(for: .milliseconds(300))
            }
            reading = nil
        }
    }
}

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
    private let copies: FileCopies
    /// How long a server may take before a message counts as queued.
    private let patience: Duration

    init(copies: FileCopies = FileCopies(), patience: Duration = .seconds(5), open: @escaping @Sendable () async throws -> Mail = Mail.onThisPhone) {
        self.copies = copies
        self.patience = patience
        self.open = open
    }

    func load() async {
        guard list == nil, case .opening = phase else { return }
        do {
            try await blocking { [copies] in copies.removeAll() }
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
        list.wakeSnoozed()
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
        if isOnScreen { list?.wakeSnoozed() }
        if isOnScreen, isFinishing { return finish() }
        if !isOnScreen, !handed.isEmpty { sendUndoable() }
        if !isOnScreen, isSending {
            finishing = UIApplication.shared.beginBackgroundTask { [weak self] in self?.finish() }
            if isFinishing { return }
        }
        restart()
    }

    /// The message `draft` waits to be sent, which goes on when the app leaves the screen. It can be undone before it
    /// `leaves`.
    func handedOver(_ draft: UInt64, leaves: Date? = nil) {
        handed.insert(draft)
        list?.toast = Toast(text: String(localized: "Sending"), draft: leaves == nil ? nil : draft, leaves: leaves)
        Task { await follow(draft, leaves: leaves ?? .now) }
    }

    private var isOffline: Bool { if case .waiting = link { true } else { false } }

    /// Says when the message `draft` waits for the server, which the sync gives no news of.
    private func follow(_ draft: UInt64, leaves: Date) async {
        try? await Task.sleep(for: .seconds(leaves.timeIntervalSinceNow))
        if !isOffline { try? await Task.sleep(for: patience) }
        guard handed.contains(draft), let scheduled = try? await list?.mail.scheduled() else { return }
        if scheduled.contains(where: { $0.row.id == draft && $0.leaving == .whenOnline }) {
            tell(String(localized: "Queued, will send when online"), of: draft)
        }
        await list?.refresh()
    }

    /// Says how it goes with the message `draft`, unless another can still be undone.
    private func tell(_ words: String, of draft: UInt64) {
        if let toast = list?.toast, let other = toast.draft, other != draft, toast.canUndo(at: .now) { return }
        list?.toast = Toast(text: words)
    }

    /// Nobody can undo what was sent once the app is gone, and the system gives it little time.
    private func sendUndoable() {
        if list?.toast?.leaves != nil { list?.toast = nil }
        Task { try? await list?.mail.sendUndoableNow() }
    }

    /// Sends the message `draft`, which waited for its time.
    func sendNow(_ draft: UInt64) async {
        guard let list else { return }
        do {
            try await list.mail.send(draft, at: nil)
            handedOver(draft)
        } catch {
            list.toast = Toast(text: error.words)
        }
        await list.refresh()
    }

    /// Answers the invitation in `message`. How it goes is said over the mail, as the reader can close meanwhile.
    func answer(_ message: UInt64, _ answer: InvitationAnswer) async {
        guard let list else { return }
        do { handedOver(try await list.mail.respond(to: message, answer)) } catch { list.toast = Toast(text: error.words) }
    }

    /// Leaves the list `message` came from, and says how it went over the mail as well.
    func unsubscribe(from message: UInt64) async {
        guard let list else { return }
        list.toast = Toast(text: String(localized: "Unsubscribing"))
        do { list.toast = Toast(text: try await list.mail.unsubscribe(from: message)) } catch { list.toast = Toast(text: error.words) }
    }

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
            forget(draft)
            tell(String(localized: "Sent"), of: draft)
            readAgain()
        case .notSent(let draft, let words):
            forget(draft)
            unsent.append(Unsent(id: draft, reason: words))
            readAgain()
        case .waiting(let reason): link = .waiting(reason)
        case .refused(let reason): link = .refused(reason)
        case .ended(let reason): link = .ended(reason)
        }
        if !isSending { finish() }
    }

    /// The message `draft` no longer waits to be sent: why it came back, if it did.
    @discardableResult
    func forget(_ draft: UInt64) -> String? {
        handed.remove(draft)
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

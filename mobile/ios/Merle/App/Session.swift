import Observation
import SwiftUI

/// Whose mail is on this phone, and the syncs that keep it coming while the app is on screen. It outlives every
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
        /// This phone no longer has the password.
        case noPassword(String)
        case ended(String)

        /// Why no sync runs, so that nothing goes out either; nil while one does.
        var stopped: String? {
            switch self {
            case .refused(let reason), .noPassword(let reason), .ended(let reason): reason
            case .connecting, .gettingMail, .inStep, .waiting: nil
            }
        }
    }

    struct Unsent: Identifiable, Equatable {
        /// The draft it is again.
        let id: UInt64
        let account: UInt64
        let reason: String
    }

    private(set) var phase = Phase.opening
    /// How the sync of each account goes.
    private var links: [UInt64: Link] = [:] { didSet { if links != oldValue { explain() } } }
    /// Since when the servers refuse the password they had.
    var refusals: [UInt64: Date] { didSet { kept.set(Dictionary(uniqueKeysWithValues: refusals.map { (String($0), $1) }), forKey: "refused") } }
    /// Messages that came back, until they are opened.
    private(set) var unsent: [Unsent] = []
    private(set) var list: MailList?
    /// The message being written.
    var composer: Composer?
    /// Another account being added over the mail.
    var adding: SignIn?
    /// What a notification that was tapped is about, until it is shown.
    var wanted: NoticeTarget?
    private(set) var isOnScreen = false
    /// Messages handed over that no server has taken or refused yet, and until when each can be undone.
    private var handed: [UInt64: Date] = [:] { didSet { explain() } }
    /// How many are being handed over, which can take a while: their files are copied first.
    private var sending = 0
    /// The time the system gives the sync to send them after the app left the screen.
    private var finishing = UIBackgroundTaskIdentifier.invalid
    /// That time and any before it that the system still counts: it ends an app that keeps one when it is over.
    private var held: Set<UIBackgroundTaskIdentifier> = []
    private var syncing: [UInt64: Task<Void, Never>] = [:]
    private var reading: Task<Void, Never>?
    private var undoing: Task<Void, Never>?
    private var explaining: Task<Void, Never>?
    private var asking: Task<Void, Never>?
    private var isStale = false
    /// Opening the mail, which the screen and a check in the background can both ask for.
    private var opening: Task<Void, Never>?
    /// Telling Rust whether the app is in front.
    private var facing: Task<Void, Never>?
    /// A look for new mail in the background. No sync starts beside it.
    var checking: Task<Void, Never>?
    private let open: @Sendable () async throws -> Mail
    private let copies: FileCopies
    private let kept: UserDefaults
    @ObservationIgnored var announce: (String) -> Void = { AccessibilityNotification.Announcement($0).post() }
    @ObservationIgnored var notices: any NoticeCenter = SystemNotices()
    /// Has the system start a check at the earliest at a time, or never.
    @ObservationIgnored var schedule: (Date?) -> Void = BackgroundCheck.schedule
    /// Asked for once it is needed: the session is made before there is an application.
    @ObservationIgnored lazy var background: any BackgroundTime = UIApplication.shared
    @ObservationIgnored var theme = Theme.shared

    init(
        copies: FileCopies = FileCopies(), kept: UserDefaults = .ofThisPhone,
        open: @escaping @Sendable () async throws -> Mail = Mail.onThisPhone
    ) {
        self.copies = copies
        self.kept = kept
        self.open = open
        let refused = kept.dictionary(forKey: "refused") as? [String: Date] ?? [:]
        refusals = Dictionary(uniqueKeysWithValues: refused.compactMap { account, day in UInt64(account).map { ($0, day) } })
    }

    /// Opens the mail once, whoever asks first. A phone that wasn't unlocked yet since it started is tried again.
    func load() async {
        let opening = opening ?? Task { await openMail() }
        self.opening = opening
        await opening.value
    }

    private func openMail() async {
        do {
            try await blocking { [copies] in copies.removeAll() }
            let mail = try await open()
            theme.show(try await mail.settings { try $0.looks() })
            if try await begin(mail) { openInbox() } else { welcome(mail) }
        } catch {
            opening = nil
            phase = .failed(error.words)
        }
    }

    private func welcome(_ mail: Mail) {
        refusals = [:]
        phase = .signedOut(SignIn(mail: mail) { [weak self] _ in _ = try await self?.begin(mail) })
    }

    /// Reads whose mail this is and starts its sync; false without an account.
    private func begin(_ mail: Mail) async throws -> Bool {
        let accounts = try await mail.accounts()
        guard !accounts.isEmpty else { return false }
        let list = MailList(mail: mail, accounts: accounts)
        self.list = list
        tellWhetherInFront()
        await list.refresh()
        await list.readPhotos()
        list.wakeSnoozed()
        restart()
        return true
    }

    func openInbox() {
        if let list { phase = .signedIn(list) }
    }

    // MARK: Sync

    func isOnScreen(_ isOnScreen: Bool) {
        guard isOnScreen != self.isOnScreen else { return }
        self.isOnScreen = isOnScreen
        if isOnScreen {
            if case .failed = phase { Task { await load() } }
            list?.wakeSnoozed()
        }
        tellWhetherInFront()
        if isOnScreen, isFinishing {
            finish()
            // The syncs go on, but for those that ended meanwhile.
            return restartEnded()
        }
        if !isOnScreen, list != nil {
            sendUndoable()
            // The syncs stop in this time: one that the system suspends keeps a check from telling of new mail.
            finishing = background.beginBackgroundTask { [weak self] in self?.expire() }
            if isFinishing {
                held.insert(finishing)
                return finishOnceSent()
            }
            schedule(soon)
        }
        restart()
    }

    /// In front nothing is raised. What was raised and read since is taken away.
    private func tellWhetherInFront() {
        guard let mail = list?.mail else { return }
        let last = facing
        facing = Task { [isOnScreen] in
            await last?.value
            do {
                let zone = TimeZone.current.identifier
                notices.takeAway(try await mail.settings { try $0.setInFront(inFront: isOnScreen, zone: zone) }.map(String.init))
            } catch {
                toast = Toast(text: error.words)
            }
        }
    }

    /// Waits until the app is in the background with every sync stopped; false when it isn't, or one still sends.
    func hasStopped() async -> Bool {
        await facing?.value
        guard !isOnScreen, !isFinishing else { return false }
        for sync in syncing.values { await sync.value }
        return !isOnScreen
    }

    /// What is said over the mail. After it, the newest message that can still be undone says so again.
    var toast: Toast? {
        get { list?.toast }
        set { list?.toast = newValue ?? undoable }
    }

    private var undoable: Toast? {
        guard composer == nil, let (draft, leaves) = handed.max(by: { $0.value < $1.value }), leaves > .now else { return nil }
        return Toast(text: String(localized: "Sending"), draft: draft, leaves: leaves)
    }

    /// Hands what is written in `composer` over to be sent, now or at `time`. The app has time for it in the background.
    func send(_ composer: Composer, at time: Date? = nil, asItIs: Bool = false) async {
        await handOver { await composer.send(at: time, asItIs: asItIs) }
    }

    /// Does `work`, which hands a message over to be sent. Until it has, the app isn't done in the background.
    private func handOver(_ work: () async throws -> Void) async rethrows {
        sending += 1
        defer {
            sending -= 1
            finishOnceSent()
        }
        try await work()
    }

    /// The message `draft` waits to be sent, which goes on when the app leaves the screen. It can be undone before it
    /// `leaves`.
    func handedOver(_ draft: UInt64, leaves: Date? = nil) {
        handed[draft] = leaves ?? .now
        toast = Toast(text: String(localized: "Sending"), draft: leaves == nil ? nil : draft, leaves: leaves)
        if !isOnScreen { sendUndoable() }
    }

    /// Says how it goes with the message `draft`, unless something else can still be undone.
    private func tell(_ words: String, of draft: UInt64) {
        if let toast, toast.draft != draft, toast.canUndo(at: .now) { return }
        toast = Toast(text: words)
    }

    /// Without a sync there is no news of what was sent. Once it can't be undone, why it stays here is said instead.
    private func explain() {
        explaining?.cancel()
        guard let reason = stopped, let (draft, leaves) = handed.max(by: { $0.value < $1.value }) else { return }
        explaining = Task {
            try? await Task.sleep(for: .seconds(max(leaves.timeIntervalSinceNow, 0)))
            if !Task.isCancelled { tell(reason, of: draft) }
        }
    }

    /// Nobody can undo what was sent once the app is gone, and the system gives it little time.
    private func sendUndoable() {
        handed = handed.mapValues { min($0, .now) }
        if toast?.leaves != nil { toast = nil }
        undoing = Task {
            // This wakes the syncs, and what they find before the app has left is never told of.
            await facing?.value
            try? await list?.mail.sendUndoableNow()
        }
    }

    /// Sends the message `draft`, which waited for its time.
    func sendNow(_ draft: UInt64) async {
        guard let list else { return }
        do {
            try await handOver {
                try await list.mail.send(draft, at: nil)
                handedOver(draft)
            }
        } catch {
            toast = Toast(text: error.words)
        }
        await list.refresh()
    }

    /// Sends a scheduled message at another time.
    func reschedule(_ draft: UInt64, at time: Date) async throws {
        try await list?.change(String(localized: "Scheduled for \(time.inSentence)")) {
            try await list?.mail.send(draft, at: time)
            forget(draft)
            return nil
        }
    }

    func deleteScheduled(_ draft: UInt64) async {
        await list?.attempt(String(localized: "Message deleted")) {
            try await list?.mail.deleteScheduled(draft)
            forget(draft)
            return nil
        }
    }

    /// Answers the invitation in `message`. How it goes is said over the mail, as the reader can close meanwhile.
    func answer(_ message: UInt64, _ answer: InvitationAnswer) async {
        guard let list else { return }
        do {
            try await handOver { handedOver(try await list.mail.respond(to: message, answer)) }
        } catch {
            toast = Toast(text: error.words)
        }
    }

    /// Leaves the list `message` came from, and says how it went over the mail as well.
    func unsubscribe(from message: UInt64) async {
        guard let list else { return }
        toast = Toast(text: String(localized: "Unsubscribing"))
        do { toast = Toast(text: try await list.mail.unsubscribe(from: message)) } catch { toast = Toast(text: error.words) }
    }

    var isFinishing: Bool { finishing != .invalid }

    /// Whether the store knows of a message on its way, or of one that is due while the server can be reached. An earlier
    /// run of the app may have handed it over.
    private var isSending: Bool {
        get async {
            if sending > 0 { return true }
            guard stopped == nil, let list else { return false }
            // ponytail: any account that can send will do, as the store doesn't say whose message it is. The system ends
            // the time in the background either way.
            let isReachable = list.accounts.contains { link(of: $0.id).canSend }
            return (try? await list.mail.isSending(isReachable: isReachable)) == true
        }
    }

    /// Ends the time in the background if nothing is being sent.
    private func finishOnceSent() {
        guard isFinishing else { return }
        asking?.cancel()
        asking = Task {
            // What could be undone until now is due.
            await undoing?.value
            if await !isSending, !Task.isCancelled { finish() }
        }
    }

    /// Ends the time in the background, and the sync with it unless the app is on screen again.
    private func finish() {
        guard isFinishing else { return }
        let time = finishing
        finishing = .invalid
        if !isOnScreen { restart() }
        let stopping = isOnScreen ? [] : Array(syncing.values)
        Task {
            await undoing?.value
            for sync in stopping { await sync.value }
            if !isOnScreen { await planCheck() }
            end(time)
        }
    }

    /// The system suspends the app now. What still stops goes on when the app does, and a check waits for it then.
    private func expire() {
        finish()
        schedule(soon)
        held.forEach(end)
    }

    private func end(_ time: UIBackgroundTaskIdentifier) {
        if held.remove(time) != nil { background.endBackgroundTask(time) }
    }

    /// How the sync of `account` goes.
    func link(of account: UInt64) -> Link { links[account] ?? .connecting }

    /// Why nothing goes out; nil while any account still can. What stops only one is said above the list.
    var stopped: String? {
        let reasons = list?.accounts.map { link(of: $0.id).stopped } ?? []
        return reasons.contains(nil) ? nil : reasons.first ?? nil
    }

    /// Checks for new mail, and starts the syncs that ended again.
    func checkNow() async {
        guard let list else { return }
        restartEnded()
        await list.mail.checkNow()
        await list.refresh()
    }

    private func restartEnded() {
        for account in list?.accounts ?? [] {
            if case .ended = link(of: account.id) { restart(account.id) }
        }
    }

    private func restart() { list?.accounts.forEach { restart($0.id) } }

    /// Does `work` while nothing syncs `account`, which goes on after, whatever came of it.
    func alone<Result: Sendable>(with account: UInt64, _ work: @escaping () async throws -> Result) async throws -> Result {
        await checking?.value
        let last = syncing[account]
        last?.cancel()
        let working = Task {
            await last?.value
            return try await work()
        }
        // What wants to sync meanwhile waits for it.
        syncing[account] = Task { _ = await working.result }
        defer { restart(account) }
        return try await working.value
    }

    /// Forgets `account`, which was removed, and how it went with it. Without another nobody is signed in.
    func forget(account: UInt64) {
        guard let list else { return }
        links[account] = nil
        accepted(account)
        unsent.removeAll { $0.account == account }
        // What was handed over doesn't say whose it is. What others still send goes on, but can't be undone from here.
        handed = [:]
        toast = nil
        // At once: a list without an account has nothing to show.
        guard list.accounts.contains(where: { $0.id != account }) else {
            self.list = nil
            return welcome(list.mail)
        }
        list.accounts.removeAll { $0.id == account }
    }

    /// Ends the running sync of `account`, then starts another while the app is on screen or still has to send: two
    /// never write at once.
    func restart(_ account: UInt64) {
        let last = syncing[account]
        last?.cancel()
        syncing[account] = Task {
            await last?.value
            await facing?.value
            guard isOnScreen || isFinishing, !Task.isCancelled, let list, list.accounts.contains(where: { $0.id == account }) else { return }
            await checking?.valueUnlessCancelled()
            if Task.isCancelled { return }
            links[account] = .connecting
            do {
                try await list.mail.sync(account) { self.hear($0, of: account) }
            } catch MailError.NoPassword(let words) {
                links[account] = .noPassword(words)
            } catch {
                links[account] = .ended(error.words)
            }
            finishOnceSent()
        }
    }

    func hear(_ news: SyncNews, of account: UInt64) {
        switch news {
        case .inbox(let stored, let total):
            links[account] = .gettingMail(stored: stored, total: total)
            accepted(account)
            return readAgain()
        case .changed: return readAgain()
        case .notices(let raise, let withdraw):
            notices.takeAway(withdraw.map(String.init))
            return notices.show(raise.map(Raised.init))
        case .inStep:
            links[account] = .inStep
            accepted(account)
            readAgain()
        case .problem(let words): toast = Toast(text: words)
        case .sent(let draft):
            forget(draft)
            tell(String(localized: "Sent"), of: draft)
            readAgain()
        case .queued(let draft):
            tell(String(localized: "Queued, will send when online"), of: draft)
            readAgain()
        case .notSent(let draft, let words):
            forget(draft)
            unsent.append(Unsent(id: draft, account: account, reason: words))
            readAgain()
        case .waiting(let reason): links[account] = .waiting(reason)
        case .refused(let reason):
            links[account] = .refused(reason)
            refused(account)
        case .ended(let reason): links[account] = .ended(reason)
        }
        finishOnceSent()
    }

    /// The message `draft` no longer waits to be sent: why it came back, if it did.
    @discardableResult
    func forget(_ draft: UInt64) -> String? {
        handed[draft] = nil
        notices.takeAway([Raised.id(of: draft)])
        finishOnceSent()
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

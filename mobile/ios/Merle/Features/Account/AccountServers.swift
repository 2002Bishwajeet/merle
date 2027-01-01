import Observation

/// An account's servers and a new password for it, being typed. Nothing is kept before both servers took them.
@MainActor @Observable
final class AccountServers {
    /// Left empty, the password this phone has is used.
    var password = ""
    var form = serverForm(email: "", servers: nil)
    private(set) var account: AccountDetails?
    private(set) var isBusy = false
    private(set) var failure: SignIn.Failure?
    private let id: UInt64
    private let session: Session

    init(_ account: UInt64, session: Session) {
        id = account
        self.session = session
    }

    func load() async {
        guard account == nil else { return }
        do {
            let account = try await session.list?.mail.settings { [id] in try $0.accountDetails(account: id) }
            guard let account else { return }
            form = serverForm(email: account.email, servers: account.servers)
            self.account = account
        } catch {
            failure = SignIn.Failure(error)
        }
    }

    /// Whether they are the account's now.
    func save() async -> Bool {
        guard let account, !isBusy else { return false }
        isBusy = true
        defer { isBusy = false }
        failure = nil
        do {
            try await session.changeServers(of: account, password: password, to: form)
            return true
        } catch {
            failure = SignIn.Failure(error)
            return false
        }
    }

    func words(for field: SignIn.Field?) -> String? { failure?.field == field ? failure?.words : nil }
}

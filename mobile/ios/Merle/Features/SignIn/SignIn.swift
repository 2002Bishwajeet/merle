import Foundation
import Observation

/// Adding an account, a question at a time: the address, then its password, and the servers only when they can't be
/// found or don't work.
@MainActor @Observable
final class SignIn: Identifiable {
    enum Step: Hashable { case address, password, servers, getting }
    enum Field: Hashable { case email, password, imapHost, imapPort, username, smtpHost, smtpPort }

    /// What to correct, and under which field it belongs; `nil` for none in particular.
    struct Failure: Equatable {
        let field: Field?
        let words: String

        init(_ error: Error) {
            words = error.words
            field =
                switch error {
                case FormError.Email, MailError.NeedsBrowser: .email
                case FormError.Password, MailError.SignInRefused: .password
                case FormError.ImapHost: .imapHost
                case FormError.ImapPort: .imapPort
                case FormError.SmtpHost: .smtpHost
                case FormError.SmtpPort: .smtpPort
                default: nil
                }
        }
    }

    /// Another account beside those there are, which skips the welcome.
    let isAdding: Bool
    var path: [Step] = []
    var typed = ""
    var password = ""
    var form = serverForm(email: "", servers: nil)
    private(set) var email = ""
    private(set) var found: FoundServers?
    private(set) var isBusy = false
    private(set) var failure: Failure?
    /// The account signed in to.
    private(set) var account: UInt64?

    private let find: @Sendable (String) async throws -> FoundServers
    private let enter: (_ email: String, _ password: String, Servers) async throws -> UInt64
    private let signedIn: (UInt64) async throws -> Void

    init(
        mail: Mail,
        isAdding: Bool = false,
        find: @escaping @Sendable (String) async throws -> FoundServers = { email in
            try await blocking { try findServers(email: email) }
        },
        enter: ((_ email: String, _ password: String, Servers) async throws -> UInt64)? = nil,
        signedIn: @escaping (UInt64) async throws -> Void
    ) {
        self.isAdding = isAdding
        self.find = find
        self.enter = enter ?? { try await mail.signIn(email: $0, password: $1, servers: $2) }
        self.signedIn = signedIn
    }

    private var step: Step? { path.last ?? (isAdding ? .address : nil) }
    var domain: String { email.split(separator: "@").last.map(String.init) ?? "" }

    /// Looks up the servers of the address typed. Ones that the network could have forged are shown before a password
    /// goes there.
    func lookUp() async {
        await attempt {
            let email = try checkEmail(typed: typed)
            let found = try await find(email)
            guard step == .address else { return }
            if email != self.email { password = "" }
            self.email = email
            self.found = found
            form = serverForm(email: email, servers: found.servers)
            path.append(found.warning != nil ? .servers : .password)
        }
    }

    /// Signs in, and keeps the account once both servers took the password. What the servers refuse is corrected on
    /// the page that has everything.
    func signIn() async {
        await attempt {
            let servers = try checkForm(email: email, password: password, form: form, found: found?.servers)
            let account: UInt64
            do {
                account = try await enter(email, password, servers)
            } catch {
                if case MailError.Offline = error { throw error }
                if path.last != .servers { path.append(.servers) }
                throw error
            }
            password = ""
            self.account = account
            try await signedIn(account)
            path.append(.getting)
        }
    }

    func changeServers() {
        failure = nil
        path.append(.servers)
    }

    func words(for field: Field?) -> String? { failure?.field == field ? failure?.words : nil }

    private func attempt(_ work: () async throws -> Void) async {
        guard !isBusy else { return }
        isBusy = true
        failure = nil
        do { try await work() } catch { failure = Failure(error) }
        isBusy = false
    }
}

import Observation

/// The name others see, as it is typed. It is saved as typed last, one change after the other.
@MainActor @Observable
final class AccountName {
    var typed = ""
    private var saved: String?
    private var isSaving = false
    private let account: UInt64
    private let session: Session

    init(of account: UInt64, session: Session) {
        self.account = account
        self.session = session
    }

    func load() async throws {
        guard saved == nil, let name = try await session.list?.mail.settings({ [account] in try $0.accountDetails(account: account) }).name else { return }
        (saved, typed) = (name, name)
    }

    func save() async throws {
        guard saved != nil, !isSaving else { return }
        isSaving = true
        defer { isSaving = false }
        while typed != saved {
            let name = typed
            try await session.rename(account, to: name)
            saved = name
        }
    }
}

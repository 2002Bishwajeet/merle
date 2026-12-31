import SwiftUI

/// The sign-in's form with what the account has.
struct AccountServersView: View {
    let session: Session
    @State private var servers: AccountServers
    @Environment(\.dismiss) private var dismiss

    init(account: UInt64, session: Session) {
        self.session = session
        _servers = State(initialValue: AccountServers(account, session: session))
    }

    var body: some View {
        CardPage(title: String(localized: "Servers and password"), line: servers.account?.email) {
            if let failure = servers.words(for: nil) { FailureLine(words: failure).padding(.top, 16) }
            VStack(alignment: .leading, spacing: 16) {
                SignInField(
                    label: "App password", prompt: String(localized: "Unchanged"), text: $servers.password,
                    failure: servers.words(for: .password), isSecret: true
                )
                .textContentType(.password)
                .submitLabel(.go)
                .onSubmit(save)
                ServerFields(form: $servers.form, words: servers.words)
            }
            .padding(.top, 16)
            .disabled(servers.account == nil)
            MainButton(servers.failure == nil ? "Save" : "Try again", busy: servers.isBusy ? "Signing in" : nil, action: save).padding(.top, 24)
        }
        .navigationBarBackButtonHidden(servers.isBusy)
        .task { await servers.load() }
    }

    private func save() {
        Task {
            guard await servers.save() else { return }
            session.toast = Toast(text: String(localized: "Servers and password saved"))
            dismiss()
        }
    }
}

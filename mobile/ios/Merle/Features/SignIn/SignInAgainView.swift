import SwiftUI

/// A new password for an account whose server refused the old one, or whose own this phone no longer has.
struct SignInAgainView: View {
    let session: Session
    let account: MailAccount
    @State private var password = ""
    @State private var failure: String?
    @State private var isBusy = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: session.refusals[account.id] == nil ? "Sign in again" : "Update password") {
            Text(account.person.email).font(.subheadline).foregroundStyle(Color.mute)
            AppPasswordField(text: $password, failure: failure).submits(enter).padding(.top, 16)
            MainButton("Sign in", busy: isBusy ? "Signing in" : nil, action: enter).padding(.top, 16)
        }
        .interactiveDismissDisabled(isBusy)
    }

    private func enter() {
        guard !isBusy else { return }
        isBusy = true
        failure = nil
        Task {
            do {
                try checkPassword(password: password)
                try await session.signInAgain(account.id, password: password)
                dismiss()
            } catch {
                failure = error.words
            }
            isBusy = false
        }
    }
}

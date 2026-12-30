import SwiftUI

/// A new password for an account whose server refused the old one.
struct SignInAgainView: View {
    let session: Session
    let email: String
    @State private var password = ""
    @State private var failure: String?
    @State private var isBusy = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: "Sign in again") {
            Text(email).font(.subheadline).foregroundStyle(Color.mute)
            AppPasswordField(text: $password, failure: failure, submit: enter).padding(.top, 16)
            MainButton("Sign in", busy: isBusy ? "Signing in" : nil, action: enter).padding(.top, 16)
        }
        .interactiveDismissDisabled(isBusy)
    }

    private func enter() {
        guard !isBusy else { return }
        guard !password.isEmpty else {
            failure = String(localized: "Enter the app password.")
            return
        }
        isBusy = true
        failure = nil
        Task {
            do {
                try await session.signInAgain(password: password)
                dismiss()
            } catch {
                failure = error.words
            }
            isBusy = false
        }
    }
}

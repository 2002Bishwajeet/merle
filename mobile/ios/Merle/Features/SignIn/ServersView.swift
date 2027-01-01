import SwiftUI

/// Everything a sign-in is made of, for when it has to be typed or corrected.
struct ServersView: View {
    @Bindable var signIn: SignIn

    var body: some View {
        SignInCard(title: "Servers and password", line: signIn.email, step: 2) {
            if let notice = signIn.found?.warning {
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Icon(.triangleAlert, size: 18)
                    Text(notice).font(.subheadline)
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.field, in: .rect(cornerRadius: 12))
                .padding(.top, 16)
            }
            if let failure = signIn.words(for: nil) { FailureLine(words: failure).padding(.top, 16) }
            VStack(alignment: .leading, spacing: 16) {
                AppPasswordField(text: $signIn.password, failure: signIn.words(for: .password))
                ServerFields(form: $signIn.form, words: signIn.words, submit: enter)
            }
            .padding(.top, 16)
            MainButton("Sign in", busy: signIn.isBusy ? "Signing in" : nil, action: enter).padding(.top, 24)
        }
        .fieldsInTurn()
        .navigationBarBackButtonHidden(signIn.isBusy)
    }

    private func enter() { Task { await signIn.signIn() } }
}

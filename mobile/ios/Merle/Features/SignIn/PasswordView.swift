import SwiftUI

struct PasswordView: View {
    @Bindable var signIn: SignIn

    var body: some View {
        SignInCard(
            picture: .signIn,
            pictureHeight: 112,
            title: "Sign in to \(signIn.domain)",
            line: signIn.email,
            step: 2
        ) {
            AdaptiveStack(alignment: .center) {
                HStack(spacing: 12) {
                    Icon(.circleCheck, size: 20).foregroundStyle(Color.ok)
                    VStack(alignment: .leading, spacing: 0) {
                        Text("Found your servers").fontWeight(.medium)
                        Group {
                            Text(verbatim: "\(signIn.form.imapHost), \(signIn.form.imapPort)")
                            Text(verbatim: "\(signIn.form.smtpHost), \(signIn.form.smtpPort)")
                        }
                        .foregroundStyle(Color.mute)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button(action: signIn.changeServers) {
                    Text("Change")
                        .fontWeight(.semibold)
                        .foregroundStyle(Color.cta)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(.rect)
                }
            }
            .font(.subheadline)
            .padding(14)
            .background(Color.field, in: .rect(cornerRadius: 12))
            .padding(.top, 16)
            AppPasswordField(text: $signIn.password, failure: signIn.words(for: .password), submit: enter).padding(.top, 16)
            if let failure = signIn.words(for: nil) { FailureLine(words: failure).padding(.top, 8) }
            Group {
                if signIn.found?.browser == .google {
                    Text("Google gives you one at [myaccount.google.com/apppasswords](https://myaccount.google.com/apppasswords), once 2-Step Verification is on. Merle keeps it in this iPhone's keychain.")
                } else {
                    Text("Make one in your provider's security settings. Merle keeps it in this iPhone's keychain.")
                }
            }
            .font(.subheadline)
            .foregroundStyle(Color.mute)
            .padding(.top, 8)
            MainButton("Sign in", busy: signIn.isBusy ? "Signing in" : nil, action: enter).padding(.top, 16)
        }
        .navigationBarBackButtonHidden(signIn.isBusy)
    }

    private func enter() { Task { await signIn.signIn() } }
}

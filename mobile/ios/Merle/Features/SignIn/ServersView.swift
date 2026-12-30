import SwiftUI

/// Everything a sign-in is made of, for when it has to be typed or corrected.
struct ServersView: View {
    @Bindable var signIn: SignIn

    var body: some View {
        SignInCard(title: "Servers and password", line: signIn.email, step: 2) {
            if let notice {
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
                AppPasswordField(text: $signIn.password, failure: signIn.words(for: .password), submit: enter)
                server("Incoming, IMAP", "imap.example.org", $signIn.form.imapHost, .imapHost, $signIn.form.imapPort, .imapPort)
                server("Outgoing, SMTP", "smtp.example.org", $signIn.form.smtpHost, .smtpHost, $signIn.form.smtpPort, .smtpPort)
                SignInField(label: "Username", prompt: String(localized: "Same as the address"), text: $signIn.form.username)
                    .textContentType(.username)
            }
            .padding(.top, 16)
            MainButton("Sign in", busy: signIn.isBusy ? "Signing in" : nil, action: enter).padding(.top, 24)
        }
        .navigationBarBackButtonHidden(signIn.isBusy)
    }

    private var notice: String? {
        guard let found = signIn.found else {
            return String(localized: "Merle found no settings for \(signIn.domain). Your provider's help pages list them.")
        }
        return found.warning
    }

    /// The port goes below its server where large text leaves no room beside it.
    private func server(
        _ label: LocalizedStringKey, _ prompt: String,
        _ host: Binding<String>, _ hostField: SignIn.Field, _ port: Binding<String>, _ portField: SignIn.Field
    ) -> some View {
        AdaptiveStack {
            SignInField(label: label, prompt: prompt, text: host, failure: signIn.words(for: hostField)).keyboardType(.URL)
            SignInField(label: "Port", text: port, failure: signIn.words(for: portField))
                .keyboardType(.numberPad)
                .containerRelativeFrame(.horizontal, alignment: .leading) { width, _ in max(88, width / 4) }
        }
    }

    private func enter() { Task { await signIn.signIn() } }
}

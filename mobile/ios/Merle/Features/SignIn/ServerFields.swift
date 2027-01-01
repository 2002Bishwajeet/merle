import SwiftUI

/// Where an account gets and sends its mail, and as whom.
struct ServerFields: View {
    @Binding var form: ServerForm
    /// What is wrong with a field.
    let words: (SignIn.Field) -> String?
    let submit: () -> Void
    @ScaledMetric private var portWidth = 96.0

    var body: some View {
        server("Incoming, IMAP", "imap.example.org", $form.imapHost, .imapHost, $form.imapPort, .imapPort)
        server("Outgoing, SMTP", "smtp.example.org", $form.smtpHost, .smtpHost, $form.smtpPort, .smtpPort)
        SignInField(label: "Username", prompt: String(localized: "Same as the address"), text: $form.username)
            .textContentType(.username)
            .submits(submit)
    }

    /// The port goes below its server where large text leaves no room beside it.
    private func server(
        _ label: LocalizedStringKey, _ prompt: String,
        _ host: Binding<String>, _ hostField: SignIn.Field, _ port: Binding<String>, _ portField: SignIn.Field
    ) -> some View {
        AdaptiveStack {
            SignInField(label: label, prompt: prompt, text: host, failure: words(hostField)).keyboardType(.URL)
            SignInField(label: "Port", text: port, failure: words(portField))
                .keyboardType(.numberPad)
                .frame(width: portWidth)
        }
    }
}

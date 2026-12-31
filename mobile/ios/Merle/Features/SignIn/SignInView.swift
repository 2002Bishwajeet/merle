import SwiftUI

/// Signing in, one question a screen: after a welcome at the first launch, or for another account over the mail.
struct SignInView: View {
    @Bindable var signIn: SignIn
    let session: Session

    var body: some View {
        NavigationStack(path: $signIn.path) {
            Group {
                if signIn.isAdding {
                    AddressView(signIn: signIn).toolbar {
                        ToolbarItem(placement: .cancellationAction) { Button(role: .close, action: close).disabled(signIn.isBusy) }
                    }
                } else {
                    WelcomeView { signIn.path = [.address] }
                }
            }
            .navigationDestination(for: SignIn.Step.self) { step in
                switch step {
                case .address: AddressView(signIn: signIn)
                case .password: PasswordView(signIn: signIn)
                case .servers: ServersView(signIn: signIn)
                case .getting:
                    GettingMailView(link: signIn.account.map(session.link(of:)) ?? .connecting) {
                        if signIn.isAdding { close() } else { session.openInbox() }
                    }
                }
            }
        }
    }

    private func close() { session.adding = nil }
}

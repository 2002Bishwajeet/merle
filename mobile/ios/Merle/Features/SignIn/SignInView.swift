import SwiftUI

/// The first launch: a welcome, then one question a screen.
struct SignInView: View {
    @Bindable var signIn: SignIn
    let session: Session

    var body: some View {
        NavigationStack(path: $signIn.path) {
            WelcomeView { signIn.path = [.address] }
                .navigationDestination(for: SignIn.Step.self) { step in
                    switch step {
                    case .address: AddressView(signIn: signIn)
                    case .password: PasswordView(signIn: signIn)
                    case .servers: ServersView(signIn: signIn)
                    case .getting: GettingMailView(link: session.link, openInbox: session.openInbox)
                    }
                }
        }
    }
}

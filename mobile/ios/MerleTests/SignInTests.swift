import Foundation
import Testing

@testable import Merle

@MainActor
struct SignInTests {
    private let servers = Servers(
        imapHost: "127.0.0.1", imapPort: 1, username: "bea@example.org",
        smtpHost: "127.0.0.1", smtpPort: 1, smtpStarttls: false, smtpUsername: "bea@example.org"
    )

    private func signIn(
        _ mail: Mail? = nil, finding find: @escaping @Sendable (String) async throws -> FoundServers
    ) throws -> SignIn {
        let signIn = SignIn(mail: try mail ?? .forTests(), find: find) { _ in Issue.record("signed in") }
        signIn.path = [.address]
        signIn.typed = " bea@example.org "
        return signIn
    }

    @Test func anAddressWithoutADomainIsCorrectedWhereItIsTyped() async throws {
        let signIn = try signIn { _ in throw MailError.Gone(message: "looked up") }
        signIn.typed = "bea"
        await signIn.lookUp()
        #expect(signIn.path == [.address])
        #expect(signIn.words(for: .email) == "Enter your email address, like ada@example.org.")
    }

    @Test func foundServersLeadToThePassword() async throws {
        let signIn = try signIn { [servers] in
            #expect($0 == "bea@example.org")
            return FoundServers(servers: servers, warning: nil, isGoogle: false)
        }
        await signIn.lookUp()
        #expect(signIn.path == [.address, .password])
        #expect(signIn.domain == "example.org")
        #expect(signIn.form.imapHost == "127.0.0.1")
    }

    @Test func serversTheNetworkCouldHaveForgedAreShownFirst() async throws {
        let signIn = try signIn { [servers] _ in FoundServers(servers: servers, warning: "unencrypted", isGoogle: false) }
        await signIn.lookUp()
        #expect(signIn.path == [.address, .servers])
        #expect(signIn.found?.warning == "unencrypted")
    }

    @Test func serversNobodyKnowsAreTyped() async throws {
        let signIn = try signIn { _ in FoundServers(servers: nil, warning: "no settings", isGoogle: false) }
        await signIn.lookUp()
        #expect(signIn.path == [.address, .servers])
        #expect((signIn.form.imapPort, signIn.form.smtpPort) == ("993", "465"))
        await signIn.signIn()
        #expect(signIn.words(for: .password) != nil)
        signIn.password = "secret"
        await signIn.signIn()
        #expect(signIn.words(for: .imapHost) != nil)
        #expect(signIn.words(for: .password) == nil)
    }

    @Test func microsoftIsSaidToComeLater() async throws {
        let signIn = try signIn { _ in throw MailError.NeedsBrowser(message: "later") }
        await signIn.lookUp()
        #expect(signIn.path == [.address])
        #expect(signIn.words(for: .email) == "later")
    }

    @Test func goingBackDuringALookUpStaysBack() async throws {
        let signIn = try signIn { [servers] _ in
            try await Task.sleep(for: .milliseconds(100))
            return FoundServers(servers: servers, warning: nil, isGoogle: false)
        }
        let looking = Task { await signIn.lookUp() }
        await Task.yield()
        signIn.path = []
        await looking.value
        #expect(signIn.path.isEmpty)
    }

    @Test func aServerThatCannotBeReachedKeepsWhatWasTypedAndNoAccount() async throws {
        let mail = try Mail.forTests()
        let signIn = try signIn(mail) { [servers] _ in FoundServers(servers: servers, warning: nil, isGoogle: false) }
        await signIn.lookUp()
        signIn.password = "secret"
        await signIn.signIn()
        #expect(signIn.path == [.address, .password, .servers])
        #expect(signIn.words(for: nil)?.contains("127.0.0.1") == true)
        #expect(signIn.password == "secret")
        #expect(try await mail.accounts().isEmpty)
    }

    @Test func withoutANetworkThePasswordPageSaysSoAndStays() async throws {
        let signIn = SignIn(
            mail: try .forTests(),
            find: { [servers] _ in FoundServers(servers: servers, warning: nil, isGoogle: false) },
            enter: { _, _, _ in throw MailError.Offline(message: "offline") }
        ) { _ in Issue.record("signed in") }
        signIn.path = [.address]
        signIn.typed = "bea@example.org"
        await signIn.lookUp()
        signIn.password = "secret"
        await signIn.signIn()
        #expect(signIn.path == [.address, .password])
        #expect(signIn.words(for: nil) == "offline")
        #expect(signIn.password == "secret")
    }

    @Test func signedInItOnlyWaitsForTheMailAndForgetsThePassword() async throws {
        var entered: [String] = []
        var isSignedIn = false
        let signIn = SignIn(
            mail: try .forTests(),
            find: { [servers] _ in FoundServers(servers: servers, warning: nil, isGoogle: false) },
            enter: { email, password, servers in
                entered = [email, password, servers.imapHost]
                return 7
            }
        ) { isSignedIn = $0 == 7 }
        signIn.path = [.address]
        signIn.typed = "bea@example.org"
        await signIn.lookUp()
        signIn.password = "secret"
        await signIn.signIn()
        #expect(entered == ["bea@example.org", "secret", "127.0.0.1"])
        #expect(isSignedIn && signIn.account == 7)
        #expect(signIn.path == [.address, .password, .getting])
        #expect(signIn.password.isEmpty)
    }

    @Test func aPasswordIsNotKeptForAnotherAddress() async throws {
        let signIn = try signIn { [servers] _ in FoundServers(servers: servers, warning: nil, isGoogle: false) }
        await signIn.lookUp()
        signIn.password = "secret"
        signIn.path = [.address]
        signIn.typed = "bea@example.com"
        await signIn.lookUp()
        #expect(signIn.password.isEmpty)
    }
}

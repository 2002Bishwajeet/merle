import Foundation
import Testing
import UIKit

@testable import Merle

/// Changing an account and taking it off the phone.
@MainActor
struct AccountSettingsTests {
    @MainActor private struct Signed {
        let session: Session
        let list: MailList
        let account: UInt64
        let passwords: Passwords
        let notices = FakeNotices()

        /// Signed in to the fake server as `name`, with the made-up account beside it or not, and on screen.
        init(as name: String, besideSamples: Bool = false) async throws {
            let store = UUID().uuidString
            let mail = try Mail.forTests(name: store)
            if besideSamples { try await mail.addSamples(20) }
            account = try await mail.signIn(toFake: name)
            passwords = Mail.passwords(of: store)
            session = Session(kept: .ofNobody()) { mail }
            session.notices = notices
            session.schedule = { _ in }
            await session.load()
            list = try #require(session.shownList)
            session.isOnScreen(true)
        }
    }

    private func form(_ account: AccountDetails) -> ServerForm { serverForm(email: account.email, servers: account.servers) }

    @Test func removingAnAccountTakesItsMailAndItsPasswordOffThePhone() async throws {
        let signed = try await Signed(as: "removed", besideSamples: true)
        let (session, list, account) = (signed.session, signed.list, signed.account)
        defer { session.isOnScreen(false) }
        try await until { session.link(of: account) == .inStep }
        #expect(try signed.passwords.load(account) == "right-password")
        session.hear(.notSent(draft: 7, words: "nobody"), of: account)
        try await session.remove(account)
        #expect(try signed.passwords.load(account) == nil)
        #expect(list.accounts.count == 1 && list.accounts[0].id != account && list.scope == list.accounts[0].id && !list.lines.isEmpty)
        #expect(try await list.mail.accounts().map(\.id) == list.accounts.map(\.id))
        #expect(session.unsent.isEmpty && session.shownList === list)
        #expect(list.folders.allSatisfy { $0.account != account })
        session.restart(account)
        await #expect(throws: MailError.self) { try await list.mail.settings { try $0.accountDetails(account: account) } }
    }

    @Test func withoutItsLastAccountTheAppWelcomesAgain() async throws {
        let signed = try await Signed(as: "last")
        try await signed.session.remove(signed.account)
        guard case .signedOut(let signIn) = signed.session.phase else {
            Issue.record("\(signed.session.phase)")
            return
        }
        #expect(!signIn.isAdding && signed.session.list == nil)
        #expect(try signed.passwords.load(signed.account) == nil)
        // Another one can be added right away.
        let mail = signed.list.mail
        _ = try await mail.signIn(toFake: "next")
        #expect(try await mail.accounts().count == 1)
    }

    /// Its time to undo is not over when the app is left, and the server takes three seconds over it.
    @Test func aMessageStillGoesOutAfterAnotherAccountWasRemoved() async throws {
        let signed = try await Signed(as: "stays")
        let (session, list) = (signed.session, signed.list)
        let other = try await list.mail.signIn(toFake: "goes")
        try await session.added(other)
        try await until { session.link(of: signed.account) == .inStep && session.link(of: other) == .inStep }
        try await list.mail.settings { try $0.setUndoSeconds(seconds: 30) }
        await session.write { try await list.mail.write(from: signed.account) }
        let composer = try #require(session.composer)
        composer.typed[.to] = "slowly@example.org"
        composer.subject = "Lisbon"
        await session.send(composer)
        guard case .sent(let leaves) = composer.ending else {
            Issue.record("\(String(describing: composer.ending))")
            return
        }

        try await session.remove(other)
        session.isOnScreen(false)
        #expect(session.isFinishing)
        try await until { !session.isFinishing }
        #expect(leaves > .now, "it didn't wait for its time")
        #expect(await session.hasStopped() && session.unsent.isEmpty)
        // One that wasn't sent would open again.
        await #expect(throws: MailError.self) { try await list.mail.draft(composer.draft.id) }
    }

    @Test func whatIsLostWithAnAccountIsSaidFirst() {
        let words = "Its mail is deleted from this iPhone and its password from the keychain. The mail on the server stays."
        #expect(AccountRemoval(drafts: 0, toSend: 0).words == words)
        #expect(AccountRemoval(drafts: 1, toSend: 2).words == "\(words) A draft that is only on this iPhone is deleted too. 2 messages that wait to be sent won't be sent.")
        #expect(AccountRemoval(drafts: 3, toSend: 1).words.hasSuffix("3 drafts that are only on this iPhone are deleted too. A message that waits to be sent won't be sent."))
    }

    @Test func serversChangeWhileTheirAccountSyncs() async throws {
        let signed = try await Signed(as: "moving")
        let (session, account) = (signed.session, signed.account)
        defer { session.isOnScreen(false) }
        try await until { session.link(of: account) == .inStep }
        let servers = AccountServers(account, session: session)
        await servers.load()
        #expect(servers.password.isEmpty && servers.form.imapHost == "127.0.0.1" && servers.form.imapPort == "31994")

        // Someone else there is another mailbox, which can't change under a sync. The kept password is used.
        servers.form.username = "moved-\(UUID().uuidString)@merle.invalid"
        #expect(await servers.save(), "\(String(describing: servers.failure))")
        #expect(try signed.passwords.load(account) == "right-password")
        let now = try await signed.list.mail.settings { try $0.accountDetails(account: account) }
        #expect(now.servers.username == servers.form.username)
        try await until { session.link(of: account) == .inStep }
        #expect(signed.list.folders.contains { $0.account == account })
    }

    @Test func aRefusedPasswordIsSaidByItsFieldAndNotKept() async throws {
        let signed = try await Signed(as: "refused")
        let (session, account) = (signed.session, signed.account)
        defer { session.isOnScreen(false) }
        try await until { session.link(of: account) == .inStep }
        let servers = AccountServers(account, session: session)
        await servers.load()
        servers.password = "wrong"
        #expect(await !servers.save())
        #expect(servers.words(for: .password)?.hasPrefix("127.0.0.1 refused this password.") == true && servers.words(for: nil) == nil)
        #expect(try signed.passwords.load(account) == "right-password")
        servers.form.smtpPort = "port"
        #expect(await !servers.save())
        #expect(servers.words(for: .smtpPort) != nil && servers.words(for: .password) == nil)
        // It goes on with what it has.
        try await until { session.link(of: account) == .inStep }
        await session.checkNow()
        #expect(session.refusals.isEmpty)
    }

    @Test func aNewPasswordIsKeptOnceTheServersTookIt() async throws {
        let signed = try await Signed(as: "changed")
        let (session, account) = (signed.session, signed.account)
        defer { session.isOnScreen(false) }
        try await until { session.refusals[account] != nil }
        await #expect(throws: MailError.self) { try await session.testConnection(of: account) }
        let servers = AccountServers(account, session: session)
        await servers.load()
        servers.password = "new-password"
        #expect(await servers.save())
        #expect(try signed.passwords.load(account) == "new-password" && session.refusals.isEmpty)
        try await session.testConnection(of: account)
    }

    @Test func anAccountWithoutAPasswordAsksForOne() async throws {
        let (session, list) = try await samplesInASession()
        let account = list.accounts[0].id
        await #expect(throws: FormError.self) { try await session.testConnection(of: account) }
        let servers = AccountServers(account, session: session)
        await servers.load()
        #expect(await !servers.save() && servers.words(for: .password) == "Enter the app password.")
    }

    @Test func aNameChangedAndChangedBackIsKeptAsItWasTypedLast() async throws {
        let (session, list) = try await samplesInASession()
        let account = list.accounts[0].id
        let kept = { try await list.mail.settings { try $0.accountDetails(account: account).name } }
        let name = AccountName(of: account, session: session)
        try await name.load()
        let first = name.typed
        #expect(try await first == kept())
        for typed in ["Be", first] {
            name.typed = typed
            try await name.save()
            #expect(try await kept() == typed)
        }

        // Typed on while the one before is being saved.
        name.typed = "Beat"
        let saving = Task { try await name.save() }
        await Task.yield()
        name.typed = "Beatrice"
        try await name.save()
        try await saving.value
        #expect(try await kept() == "Beatrice" && list.accounts[0].person.name == "Beatrice")
    }

    @Test func aNameAndAPhotoShowWhereverTheAccountIsDrawn() async throws {
        let (session, list) = try await samplesInASession()
        let account = list.accounts[0].id
        try await session.rename(account, to: "Beatrice")
        #expect(list.accounts[0].person.name == "Beatrice" && list.account.person.name == "Beatrice")
        #expect(list.photos.isEmpty)
        try await session.setPhoto(SquarePhoto.png(of: picture(300, 200)), of: account)
        #expect(list.photos[account]?.size == CGSize(width: 176, height: 176))
        let again = Session(kept: .ofNobody()) { [mail = list.mail] in mail }
        await again.load()
        #expect(again.shownList?.photos[account] != nil && again.shownList?.accounts[0].person.name == "Beatrice")
        try await session.setPhoto(nil, of: account)
        #expect(list.photos.isEmpty)
    }

    @Test func aPictureIsCutToTheSquareInItsMiddle() throws {
        for (width, height) in [(400, 200), (200, 400), (2000, 90)] {
            let cut = try #require(UIImage(data: try SquarePhoto.png(of: picture(width, height)))?.cgImage)
            #expect(cut.width == 176 && cut.height == 176)
            // Red at the ends is cut off, and the blue in the middle fills it.
            for (x, y) in [(3, 3), (172, 172), (88, 88)] { #expect(color(of: cut, x, y) == [0, 0, 255], "\(width) x \(height) at \(x), \(y)") }
        }
        #expect(throws: SquarePhoto.Unreadable.self) { try SquarePhoto.png(of: Data("no picture".utf8)) }
    }

    /// Blue, with red where a square of its middle doesn't reach.
    private func picture(_ width: Int, _ height: Int) -> Data {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let side = min(width, height)
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).jpegData(withCompressionQuality: 1) { page in
            UIColor.red.setFill()
            page.fill(CGRect(x: 0, y: 0, width: width, height: height))
            UIColor.blue.setFill()
            let spare = 8
            page.fill(CGRect(x: (width - side) / 2 - spare, y: (height - side) / 2 - spare, width: side + 2 * spare, height: side + 2 * spare))
        }
    }

    /// Red, green and blue there, near enough for a JPEG.
    private func color(of image: CGImage, _ x: Int, _ y: Int) -> [Int] {
        var pixel = [UInt8](repeating: 0, count: 4)
        let context = CGContext(
            data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )
        context?.draw(image, in: CGRect(x: -x, y: y - image.height + 1, width: image.width, height: image.height))
        return pixel.prefix(3).map { Int((Double($0) / 255).rounded()) * 255 }
    }
}

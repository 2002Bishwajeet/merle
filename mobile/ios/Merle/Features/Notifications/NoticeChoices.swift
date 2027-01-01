import Foundation
import Observation

/// What notifications say and when, and whether there are any: that takes the system's leave as well.
@MainActor @Observable
final class NoticeChoices {
    private(set) var settings: NoticeSettings?
    private(set) var permission = NoticePermission.notAsked
    private(set) var failure: String?
    private var isAsking = false
    /// How often something was chosen or asked: what was being read meanwhile no longer holds.
    private var changes = 0
    private let mail: Mail
    private let center: any NoticeCenter

    init(mail: Mail, center: any NoticeCenter) {
        self.mail = mail
        self.center = center
    }

    var isOn: Bool { isAsking || settings?.on == true && permission == .allowed }

    /// Also after the app was away: the system's answer can change in its own settings.
    func load() async {
        let before = changes
        let permission = await center.permission()
        do {
            let settings = try await mail.settings { try $0.noticeSettings() }
            if before == changes { (self.permission, self.settings) = (permission, settings) }
        } catch {
            failure = error.words
        }
    }

    /// The system is asked when they are turned on, not before. Where it refuses, they stay off.
    func turn(on: Bool) async {
        guard on else { return await change { $0.on = false } keep: { try $0.setNoticesOn(on: false) } }
        isAsking = true
        permission = await center.ask()
        changes += 1
        if permission == .allowed { await change { $0.on = true } keep: { try $0.setNoticesOn(on: true) } }
        isAsking = false
    }

    func show(_ shows: NotifyShows) async { await change { $0.shows = shows } keep: { try $0.setNoticeShows(shows: shows) } }

    func tell(of mail: NotifyMail, for account: UInt64) async {
        await change { settings in
            if let place = settings.accounts.firstIndex(where: { $0.account == account }) { settings.accounts[place].mail = mail }
        } keep: {
            try $0.setNoticeMail(account: account, mail: mail)
        }
    }

    func setQuietHours(_ on: Bool) async { await change { $0.quietHours = on } keep: { try $0.setQuietHours(on: on) } }
    func setQuietWeekends(_ on: Bool) async { await change { $0.quietWeekends = on } keep: { try $0.setQuietWeekends(quiet: on) } }

    func setQuietTimes(from: UInt16, to: UInt16) async {
        await change { ($0.quietFrom, $0.quietTo) = (from, to) } keep: { try $0.setQuietTimes(from: from, to: to) }
    }

    /// Shows it at once, and what the store has after all when it can't be kept.
    private func change(_ edit: (inout NoticeSettings) -> Void, keep: @Sendable (MailStore) throws -> Void) async {
        guard var settings else { return }
        edit(&settings)
        self.settings = settings
        changes += 1
        failure = nil
        do {
            try await mail.settings(keep)
        } catch {
            await load()
            failure = error.words
        }
    }
}

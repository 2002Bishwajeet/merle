import SwiftUI

/// Whether new mail is told of, and then what is said of which mail and when. All off until it is turned on.
struct NotificationsView: View {
    @State private var choices: NoticeChoices
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL

    init(list: MailList, center: any NoticeCenter) { _choices = State(initialValue: NoticeChoices(mail: list.mail, center: center)) }

    var body: some View {
        CardPage(title: String(localized: "Notifications")) {
            SettingToggle(
                title: "New mail", note: String(localized: "Shows a notification when mail arrives in an Inbox."),
                isOn: Binding { choices.isOn } set: { on in Task { await choices.turn(on: on) } }
            )
            .disabled(choices.settings == nil)
            .padding(.top, 8)
            if let failure = choices.failure { FailureLine(words: failure).padding(.vertical, 8) }
            if choices.permission == .refused {
                FailureLine(words: String(localized: "This iPhone doesn't let Merle show notifications. Allow them in Settings, then turn them on here."))
                OutlinedButton(title: "Open Settings", icon: .externalLink) {
                    if let settings = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(settings) }
                }
                .padding(.top, 12)
            }
            if choices.isOn, let settings = choices.settings { details(settings) }
        }
        .onChange(of: scenePhase, initial: true) { if scenePhase == .active { Task { await choices.load() } } }
    }

    @ViewBuilder private func details(_ settings: NoticeSettings) -> some View {
        NoticePreview(shows: settings.shows).padding(.top, 12)
        CardHeading("What it shows")
        shows("Sender and subject", "An encrypted message shows only its sender.", .senderAndSubject, settings)
        shows("Sender only", nil, .senderOnly, settings)
        shows("Only that mail came", nil, .onlyThatMailCame, settings)
        CardHeading("Which mail")
        ForEach(settings.accounts, id: \.account) { account in
            ChoiceRow(
                title: "\(account.email)", choices: [NotifyMail.all, .primary, .nothing], name: \.title,
                choice: Binding { account.mail } set: { mail in Task { await choices.tell(of: mail, for: account.account) } }
            )
        }
        CardHeading("Quiet hours")
        let (from, to) = (QuietTime(minutes: settings.quietFrom), QuietTime(minutes: settings.quietTo))
        SettingToggle(
            title: "\(from.words) to \(to.words)", note: String(localized: "Mail keeps arriving. At \(to.words) one notification says how much."),
            isOn: Binding { settings.quietHours } set: { on in Task { await choices.setQuietHours(on) } }
        )
        if settings.quietHours {
            QuietTimePicker(title: "From", minutes: from.minutes) { from in Task { await choices.setQuietTimes(from: from, to: to.minutes) } }
            QuietTimePicker(title: "To", minutes: to.minutes) { to in Task { await choices.setQuietTimes(from: from.minutes, to: to) } }
        }
        SettingToggle(
            title: "All day on Saturday and Sunday",
            isOn: Binding { settings.quietWeekends } set: { on in Task { await choices.setQuietWeekends(on) } }
        )
    }

    private func shows(_ title: LocalizedStringKey, _ note: LocalizedStringKey?, _ shows: NotifyShows, _ settings: NoticeSettings) -> some View {
        RadioRow(title: title, note: note, isChosen: settings.shows == shows) { Task { await choices.show(shows) } }
    }
}

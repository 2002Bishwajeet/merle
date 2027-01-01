import SwiftUI

struct SettingsPageView: View {
    let page: SettingsPage
    let list: MailList
    let session: Session
    let open: (SettingsPage) -> Void
    let openTabs: () -> Void

    var body: some View {
        switch page {
        case .all: SettingsView(list: list, session: session, open: open)
        case .inbox: InboxSettingsView(openTabs: openTabs)
        case .appearance: AppearanceView(session: session)
        case .notifications: NotificationsView(list: list, center: session.notices)
        case .about: AboutView(openLicences: { open(.licences) })
        case .licences: LicencesView()
        case .account(let id): AccountView(id: id, list: list, session: session) { open(.servers(id)) }
        case .servers(let id): AccountServersView(account: id, session: session)
        }
    }
}

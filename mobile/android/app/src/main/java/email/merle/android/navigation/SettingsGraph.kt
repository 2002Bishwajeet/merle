package email.merle.android.navigation

import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavController
import androidx.navigation.NavGraphBuilder
import androidx.navigation.compose.composable
import androidx.navigation.toRoute
import email.merle.android.R
import email.merle.android.account.AccountScreen
import email.merle.android.account.AccountViewModel
import email.merle.android.account.ServersScreen
import email.merle.android.account.ServersViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.list.MailListViewModel
import email.merle.android.notifications.NotificationsScreen
import email.merle.android.notifications.NotificationsViewModel
import email.merle.android.session.SessionViewModel
import email.merle.android.settings.AboutScreen
import email.merle.android.settings.AppearanceScreen
import email.merle.android.settings.AppearanceViewModel
import email.merle.android.settings.InboxSettingsScreen
import email.merle.android.settings.InboxSettingsViewModel
import email.merle.android.settings.LicencesScreen
import email.merle.android.settings.SettingsAction
import email.merle.android.settings.SettingsScreen
import email.merle.android.settings.SettingsViewModel

/** The settings, and the pages below them. */
fun NavGraphBuilder.settings(nav: NavController, mail: MailRepository, session: SessionViewModel, list: MailListViewModel) {
    val open = { route: Any -> nav.navigate(route) { launchSingleTop = true } }
    composable<SettingsRoute> {
        SettingsScreen(viewModel { SettingsViewModel(mail) }, session) { action ->
            when (action) {
                SettingsAction.Back -> nav.popBackStack<SettingsRoute>(inclusive = true)
                is SettingsAction.OpenAccount -> open(AccountRoute(action.account.toLong()))
                SettingsAction.AddAccount -> open(AddAccountRoute)
                SettingsAction.OpenAppearance -> open(AppearanceRoute)
                SettingsAction.OpenInbox -> open(InboxSettingsRoute)
                SettingsAction.OpenNotifications -> open(NotificationsRoute)
                SettingsAction.OpenAbout -> open(AboutRoute)
                is SettingsAction.SetUndoSeconds, is SettingsAction.HideMail -> Unit
            }
        }
    }
    composable<AccountRoute> { entry ->
        val account = entry.toRoute<AccountRoute>().account
        val viewModel = viewModel {
            AccountViewModel(mail, session, account.toULong()) {
                val left = session.uiState.value.accounts
                list.openInbox(left.singleOrNull()?.id)
                if (left.isNotEmpty()) list.say(Words.Own(R.string.account_removed))
            }
        }
        AccountScreen(viewModel, account.toULong(), session, list, { open(ServersRoute(account)) }) { nav.popBackStack<AccountRoute>(inclusive = true) }
    }
    composable<ServersRoute> { entry ->
        val account = entry.toRoute<ServersRoute>().account.toULong()
        val signedIn by session.uiState.collectAsStateWithLifecycle()
        val name = signedIn.accounts.firstOrNull { it.id == account }?.person?.name.orEmpty()
        ServersScreen(viewModel { ServersViewModel(mail, session, account) }, name) { nav.popBackStack<ServersRoute>(inclusive = true) }
    }
    composable<AppearanceRoute> { AppearanceScreen(viewModel { AppearanceViewModel(mail) }) { nav.popBackStack<AppearanceRoute>(inclusive = true) } }
    composable<InboxSettingsRoute> {
        InboxSettingsScreen(viewModel { InboxSettingsViewModel(mail) }, { open(TabsRoute) }) { nav.popBackStack<InboxSettingsRoute>(inclusive = true) }
    }
    composable<NotificationsRoute> { NotificationsScreen(viewModel { NotificationsViewModel(mail) }) { nav.popBackStack<NotificationsRoute>(inclusive = true) } }
    composable<AboutRoute> { AboutScreen({ open(LicencesRoute) }) { nav.popBackStack<AboutRoute>(inclusive = true) } }
    composable<LicencesRoute> { LicencesScreen { nav.popBackStack<LicencesRoute>(inclusive = true) } }
}

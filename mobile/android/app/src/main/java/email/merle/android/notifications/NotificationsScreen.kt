package email.merle.android.notifications

import android.Manifest
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.CardHeading
import email.merle.android.design.CardPage
import email.merle.android.design.ChoiceRow
import email.merle.android.design.FailureLine
import email.merle.android.design.QuietButton
import email.merle.android.design.RadioRow
import email.merle.android.design.ToggleRow
import email.merle.core.NoticeSettings
import email.merle.core.NotifyMail
import email.merle.core.NotifyShows

@Composable
fun NotificationsScreen(viewModel: NotificationsViewModel, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(RequestPermission()) { viewModel.turnOn() }
    LifecycleResumeEffect(viewModel) {
        viewModel.load()
        onPauseOrDispose {}
    }
    NotificationsContent(state) { action ->
        when (action) {
            NotificationsAction.Back -> close()
            is NotificationsAction.Turn -> when {
                !action.on -> viewModel.turnOff()
                Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || viewModel.isAllowed -> viewModel.turnOn()
                else -> {
                    viewModel.asking()
                    ask.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            }
            NotificationsAction.OpenSystemSettings -> context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            is NotificationsAction.Show -> viewModel.show(action.shows)
            is NotificationsAction.TellOf -> viewModel.tellOf(action.mail, action.account)
            is NotificationsAction.SetQuietHours -> viewModel.setQuietHours(action.on)
            is NotificationsAction.SetQuietTimes -> viewModel.setQuietTimes(action.from, action.to)
            is NotificationsAction.SetQuietWeekends -> viewModel.setQuietWeekends(action.on)
        }
    }
}

/** Whether new mail is told of, and then what is said of which mail and when. All off until it is turned on. */
@Composable
fun NotificationsContent(state: NotificationsUiState, onAction: (NotificationsAction) -> Unit) =
    CardPage(stringResource(R.string.notifications), stringResource(R.string.back_to, stringResource(R.string.settings)), { onAction(NotificationsAction.Back) }) {
        val inset = Modifier.padding(horizontal = 24.dp)
        ToggleRow(stringResource(R.string.new_mail), state.isOn, stringResource(R.string.new_mail_line), isEnabled = state.settings != null) { onAction(NotificationsAction.Turn(it)) }
        state.failure?.let { FailureLine(it, inset.padding(vertical = 8.dp)) }
        if (state.isRefused) {
            FailureLine(Words.Own(R.string.notifications_refused), inset.padding(top = 8.dp))
            QuietButton(stringResource(R.string.open_system_settings), inset.padding(top = 12.dp), R.drawable.ic_external_link) { onAction(NotificationsAction.OpenSystemSettings) }
        }
        if (state.isOn && state.settings != null) Details(state.settings, onAction)
    }

@Composable
private fun Details(settings: NoticeSettings, onAction: (NotificationsAction) -> Unit) {
    NoticePreview(settings.shows, Modifier.padding(start = 24.dp, top = 12.dp, end = 24.dp))
    CardHeading(stringResource(R.string.what_it_shows))
    val shows = @Composable { title: Int, note: Int?, one: NotifyShows ->
        RadioRow(stringResource(title), settings.shows == one, note?.let { stringResource(it) }) { onAction(NotificationsAction.Show(one)) }
    }
    shows(R.string.shows_subject, R.string.shows_subject_line, NotifyShows.SENDER_AND_SUBJECT)
    shows(R.string.shows_sender, null, NotifyShows.SENDER_ONLY)
    shows(R.string.shows_nothing, null, NotifyShows.ONLY_THAT_MAIL_CAME)
    CardHeading(stringResource(R.string.which_mail))
    settings.accounts.forEachIndexed { position, (account, email, mail) ->
        if (position > 0) HorizontalDivider(Modifier.padding(horizontal = 24.dp))
        ChoiceRow(email, NotifyMail.entries, mail, { stringResource(it.title) }) { onAction(NotificationsAction.TellOf(it, account)) }
    }
    CardHeading(stringResource(R.string.quiet_hours))
    val (from, to) = settings.quietFrom to settings.quietTo
    ToggleRow(stringResource(R.string.quiet_from_to, timeOfDay(from), timeOfDay(to)), settings.quietHours, stringResource(R.string.quiet_line, timeOfDay(to))) { onAction(NotificationsAction.SetQuietHours(it)) }
    if (settings.quietHours) {
        QuietTimeRow(stringResource(R.string.quiet_from), from) { onAction(NotificationsAction.SetQuietTimes(it, to)) }
        QuietTimeRow(stringResource(R.string.quiet_to), to) { onAction(NotificationsAction.SetQuietTimes(from, it)) }
    }
    HorizontalDivider(Modifier.padding(horizontal = 24.dp))
    ToggleRow(stringResource(R.string.quiet_weekends), settings.quietWeekends) { onAction(NotificationsAction.SetQuietWeekends(it)) }
}

private val NotifyMail.title: Int
    get() = when (this) {
        NotifyMail.ALL -> R.string.all_new_mail
        NotifyMail.PRIMARY -> R.string.primary_only
        NotifyMail.NOTHING -> R.string.nothing
    }

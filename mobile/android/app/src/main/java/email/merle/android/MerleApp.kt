package email.merle.android

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import email.merle.android.data.MailRepository
import email.merle.android.design.MerleTheme
import email.merle.android.navigation.MerleNavHost
import email.merle.android.session.CannotOpen
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInScreen

/** Signing in, or the mail once an account is there. A cover can hide it while the user [isElsewhere]. */
@Composable
fun MerleApp(mail: MailRepository, session: SessionViewModel = viewModel { SessionViewModel(mail) }, isElsewhere: Boolean = false) {
    val looks by mail.looks.collectAsStateWithLifecycle()
    val state by session.uiState.collectAsStateWithLifecycle()
    val hidesMail by mail.hidesMail.collectAsStateWithLifecycle()
    val activity = LocalActivity.current
    LifecycleStartEffect(session) {
        session.isOnScreen(true)
        // Turning the phone makes the activity anew, which is no reason to connect again.
        onStopOrDispose {
            if (activity?.isChangingConfigurations != true) session.isOnScreen(false, forAnother = (activity as? MainActivity)?.hasOpenedAnother == true)
        }
    }
    MerleTheme(looks) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surfaceContainer, contentColor = MaterialTheme.colorScheme.onSurface) {
            when (val phase = state.phase) {
                Phase.Opening -> Unit
                is Phase.Failed -> CannotOpen(phase.reason)
                Phase.SignedOut -> SignInScreen(mail, session)
                Phase.SignedIn -> MerleNavHost(mail, session)
            }
            if (hidesMail && isElsewhere) Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surfaceContainer) {}
        }
    }
}

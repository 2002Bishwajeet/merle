package email.merle.android.signin

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.togetherWith
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import email.merle.android.data.MailRepository
import email.merle.android.design.enter
import email.merle.android.design.exit
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInUiState.Step

/** The first launch: a welcome, then one question a screen. */
@Composable
fun SignInScreen(
    mail: MailRepository,
    session: SessionViewModel,
    viewModel: SignInViewModel = viewModel { SignInViewModel(mail, createSavedStateHandle()) { session.begin() } },
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    SignInContent(state, viewModel.fields, signedIn.link) { action ->
        when (action) {
            SignInAction.Start -> viewModel.start()
            SignInAction.LookUp -> viewModel.lookUp()
            SignInAction.SignIn -> viewModel.signIn()
            SignInAction.ChangeServers -> viewModel.changeServers()
            SignInAction.OpenInbox -> session.openInbox()
            SignInAction.Back -> viewModel.back()
        }
    }
}

@Composable
fun SignInContent(state: SignInUiState, fields: SignInFields, link: Link, onAction: (SignInAction) -> Unit) {
    val motion = MaterialTheme.motionScheme
    // The app is left from the welcome and once signed in.
    BackHandler(state.step != null && state.step != Step.GETTING) { if (state.canGoBack) onAction(SignInAction.Back) }
    AnimatedContent(
        state.path,
        transitionSpec = {
            val way = if (targetState.size >= initialState.size) 1 else -1
            motion.enter(way) togetherWith motion.exit(way)
        },
    ) { path ->
        when (path.lastOrNull()) {
            null -> WelcomePage { onAction(SignInAction.Start) }
            Step.ADDRESS -> AddressPage(state, fields, onAction)
            Step.PASSWORD -> PasswordPage(state, fields, onAction)
            Step.SERVERS -> ServersPage(state, fields, onAction)
            Step.GETTING -> GettingMailPage(link) { onAction(SignInAction.OpenInbox) }
        }
    }
}

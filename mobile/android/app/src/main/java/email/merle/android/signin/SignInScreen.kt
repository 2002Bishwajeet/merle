package email.merle.android.signin

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import email.merle.android.data.MailRepository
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
    // The app is left from the welcome and once signed in. A sign-in under way is waited for.
    BackHandler(state.step != null && state.step != Step.GETTING) {
        if (!state.isBusy || state.step == Step.ADDRESS) onAction(SignInAction.Back)
    }
    AnimatedContent(
        state.path,
        transitionSpec = {
            val way = if (targetState.size >= initialState.size || targetState.lastOrNull() == Step.GETTING) 1 else -1
            slideInHorizontally(motion.defaultSpatialSpec()) { way * it / 8 } + fadeIn(motion.defaultEffectsSpec()) togetherWith
                slideOutHorizontally(motion.defaultSpatialSpec()) { -way * it / 8 } + fadeOut(motion.fastEffectsSpec())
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

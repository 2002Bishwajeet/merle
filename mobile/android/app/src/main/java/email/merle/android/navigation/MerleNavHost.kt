package email.merle.android.navigation

import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import email.merle.android.R
import email.merle.android.list.MailListScreen
import email.merle.android.list.MailListViewModel
import email.merle.android.reader.ReaderScreen

/** The app's screens, and the notice over them. */
@Composable
fun MerleNavHost(list: MailListViewModel = viewModel()) {
    val nav = rememberNavController()
    val motion = MaterialTheme.motionScheme
    Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surfaceContainer)) {
        NavHost(
            nav,
            MailListRoute,
            enterTransition = { slideInHorizontally(motion.defaultSpatialSpec()) { it / 8 } + fadeIn(motion.defaultEffectsSpec()) },
            exitTransition = { slideOutHorizontally(motion.defaultSpatialSpec()) { -it / 8 } + fadeOut(motion.fastEffectsSpec()) },
            popEnterTransition = { slideInHorizontally(motion.defaultSpatialSpec()) { -it / 8 } + fadeIn(motion.defaultEffectsSpec()) },
            popExitTransition = { slideOutHorizontally(motion.defaultSpatialSpec()) { it / 8 } + fadeOut(motion.fastEffectsSpec()) },
        ) {
            composable<MailListRoute> {
                MailListScreen(list) { thread ->
                    val folder = list.uiState.value.folder ?: return@MailListScreen
                    nav.navigate(ReaderRoute(folder.id.toLong(), thread.toLong())) { launchSingleTop = true }
                }
            }
            composable<ReaderRoute> { ReaderScreen(viewModel(), list) { nav.popBackStack<MailListRoute>(inclusive = false) } }
        }
        Notices(list, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 88.dp))
    }
}

/** What was just done, with a way back where there is one. */
@Composable
private fun Notices(list: MailListViewModel, modifier: Modifier) {
    val state by list.uiState.collectAsStateWithLifecycle()
    val snackbars = remember { SnackbarHostState() }
    val undo = stringResource(R.string.undo)
    LaunchedEffect(state.notice) {
        val notice = state.notice ?: return@LaunchedEffect
        val action = undo.takeIf { notice.change != null }
        val result = snackbars.showSnackbar(notice.text, action, duration = if (action == null) SnackbarDuration.Short else SnackbarDuration.Long)
        list.heard(notice)
        if (result == SnackbarResult.ActionPerformed) notice.change?.let(list::undo)
    }
    SnackbarHost(snackbars, modifier)
}

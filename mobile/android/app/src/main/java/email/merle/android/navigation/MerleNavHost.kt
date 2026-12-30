package email.merle.android.navigation

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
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
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.toRoute
import email.merle.android.R
import email.merle.android.compose.ComposeScreen
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.compose.ComposeViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.design.enter
import email.merle.android.design.exit
import email.merle.android.design.isLargeText
import email.merle.android.list.MailListAction
import email.merle.android.list.MailListScreen
import email.merle.android.list.MailListViewModel
import email.merle.android.reader.ReaderScreen
import email.merle.android.reader.ReaderViewModel
import email.merle.android.search.SearchScreen
import email.merle.android.search.SearchViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.core.AnswerKind
import email.merle.core.FolderRole
import email.merle.core.FoundEmail
import email.merle.core.FoundPlace
import email.merle.core.MailAccount

/** The app's screens, and the notice over them. */
@Composable
fun MerleNavHost(
    mail: MailRepository,
    account: MailAccount,
    session: SessionViewModel,
    list: MailListViewModel = viewModel { MailListViewModel(mail, account, createSavedStateHandle()) },
) {
    val nav = rememberNavController()
    val current by nav.currentBackStackEntryAsState()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    val ended = { ending: Ending ->
        nav.popBackStack()
        when (ending) {
            Ending.Sent -> if (signedIn.link is Link.Waiting) list.say(Words.Own(R.string.sends_when_online))
            Ending.InDrafts -> list.say(Words.Own(R.string.saved_in_drafts))
            Ending.Gone -> Unit
            is Ending.NotOpened -> list.say(ending.reason)
        }
    }
    val motion = MaterialTheme.motionScheme
    Box(Modifier.fillMaxSize()) {
        NavHost(
            nav,
            MailListRoute,
            enterTransition = { motion.enter(1) },
            exitTransition = { motion.exit(1) },
            popEnterTransition = { motion.enter(-1) },
            popExitTransition = { motion.exit(-1) },
        ) {
            composable<MailListRoute> {
                MailListScreen(list, session) { action ->
                    val route: Any = when (action) {
                        is MailListAction.OpenDraft -> DraftRoute(action.draft.toLong())
                        is MailListAction.Open -> conversationRoute(list.uiState.value.folder?.role, action.folder, action.thread)
                        MailListAction.Compose -> WriteRoute
                        MailListAction.Search -> SearchRoute(list.uiState.value.folder?.id?.toLong())
                    }
                    nav.navigate(route) { launchSingleTop = true }
                }
            }
            composable<SearchRoute> { entry ->
                val folder = entry.toRoute<SearchRoute>().folder?.toULong()
                val search = viewModel { SearchViewModel(mail, folder, createSavedStateHandle()) }
                val open = { email: FoundEmail, place: FoundPlace ->
                    val role = list.uiState.value.folders.firstOrNull { it.id == email.folder }?.role
                    nav.navigate(conversationRoute(role, email.folder, place.thread, place.message)) { launchSingleTop = true }
                }
                SearchScreen(search, open) { nav.popBackStack<SearchRoute>(inclusive = true) }
            }
            composable<ReaderRoute> { entry ->
                // Not while an answer is written over it.
                val isLeft = current?.destination?.run { hasRoute<MailListRoute>() || hasRoute<SearchRoute>() } == true
                val route = entry.toRoute<ReaderRoute>()
                val reader = viewModel { ReaderViewModel(mail, route.folder.toULong(), route.thread.toULong(), route.message?.toULong()) }
                val answer = { message: ULong, kind: AnswerKind -> nav.navigate(AnswerRoute(message.toLong(), kind)) { launchSingleTop = true } }
                ReaderScreen(reader, list, isLeft, answer) { nav.popBackStack<ReaderRoute>(inclusive = true) }
            }
            composable<WriteRoute> {
                ComposeScreen(viewModel { ComposeViewModel(mail, createSavedStateHandle()) { mail.read { it.write(account.id) } } }, ended)
            }
            composable<DraftRoute> { entry ->
                val route = entry.toRoute<DraftRoute>()
                ComposeScreen(viewModel { ComposeViewModel(mail, createSavedStateHandle()) { mail.openDraft(route.draft.toULong()) } }, ended)
            }
            composable<SavedDraftRoute> { entry ->
                val route = entry.toRoute<SavedDraftRoute>()
                val draft = viewModel { ComposeViewModel(mail, createSavedStateHandle()) { mail.read { it.editDraft(route.folder.toULong(), route.thread.toULong(), route.message?.toULong()) } } }
                ComposeScreen(draft) { ending ->
                    ended(ending)
                    // One that can't be edited here can still be read.
                    if (ending is Ending.NotOpened) nav.navigate(ReaderRoute(route.folder, route.thread, route.message))
                }
            }
            composable<AnswerRoute> { entry ->
                val route = entry.toRoute<AnswerRoute>()
                val answer = viewModel { ComposeViewModel(mail, createSavedStateHandle()) { mail.answer(route.message.toULong(), route.kind, account.id) } }
                ComposeScreen(answer, ended)
            }
        }
        // Above what is at the bottom: Compose or the reader's toolbar, or the lower bar of a message being written, which large text makes as high.
        val isWriting = current?.destination?.run { !hasRoute<MailListRoute>() && !hasRoute<ReaderRoute>() } == true
        Notices(list, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().imePadding().padding(bottom = if (isWriting && !isLargeText) 56.dp else 88.dp))
    }
}

/** Opens a conversation of the folder with this [role]: one of Drafts to go on with it, any other to read it. */
private fun conversationRoute(role: FolderRole?, folder: ULong, thread: ULong, message: ULong? = null): Any =
    if (role == FolderRole.DRAFTS) SavedDraftRoute(folder.toLong(), thread.toLong(), message?.toLong()) else ReaderRoute(folder.toLong(), thread.toLong(), message?.toLong())

/** What was just done, with a way back where there is one. */
@Composable
private fun Notices(list: MailListViewModel, modifier: Modifier) {
    val state by list.uiState.collectAsStateWithLifecycle()
    val snackbars = remember { SnackbarHostState() }
    val undo = stringResource(R.string.undo)
    val resources = LocalResources.current
    LaunchedEffect(state.notice) {
        val notice = state.notice ?: return@LaunchedEffect
        val action = undo.takeIf { notice.change != null }
        val result = snackbars.showSnackbar(notice.words.text(resources), action, duration = if (action == null) SnackbarDuration.Short else SnackbarDuration.Long)
        list.heard(notice)
        if (result == SnackbarResult.ActionPerformed) notice.change?.let(list::undo)
    }
    SnackbarHost(snackbars, modifier)
}

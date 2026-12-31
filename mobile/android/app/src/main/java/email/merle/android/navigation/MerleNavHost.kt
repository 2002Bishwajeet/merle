package email.merle.android.navigation

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavController
import androidx.navigation.NavDestination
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
import email.merle.android.data.Notice
import email.merle.android.data.Words
import email.merle.android.design.enter
import email.merle.android.design.exit
import email.merle.android.design.isLargeText
import email.merle.android.design.momentOf
import email.merle.android.list.MailListAction
import email.merle.android.list.MailListScreen
import email.merle.android.list.MailListViewModel
import email.merle.android.reader.ReaderScreen
import email.merle.android.reader.ReaderViewModel
import email.merle.android.search.SearchScreen
import email.merle.android.search.SearchViewModel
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
    val context = LocalContext.current
    DisposableEffect(nav) {
        val heard = NavController.OnDestinationChangedListener { _, destination, _ -> list.isWriting(destination.isWriting) }
        nav.addOnDestinationChangedListener(heard)
        onDispose { nav.removeOnDestinationChangedListener(heard) }
    }
    val ended = { ending: Ending ->
        nav.popBackStack()
        when (ending) {
            is Ending.Scheduled -> list.say(Notice(Words.Own(R.string.scheduled_for, Words.Said(momentOf(context, ending.at))), draft = ending.draft))
            Ending.InDrafts -> list.say(Words.Own(R.string.saved_in_drafts))
            Ending.Sent, Ending.Gone -> Unit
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
                MailListScreen(list, session) go@{ action ->
                    // A second tap comes before the first one's screen covers the list.
                    if (nav.currentDestination?.hasRoute<MailListRoute>() == false) return@go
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
                ComposeScreen(viewModel { ComposeViewModel(mail, createSavedStateHandle(), route.isUndone) { mail.openDraft(route.draft.toULong()) } }, ended)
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
        val isLow = current?.destination?.run { !hasRoute<MailListRoute>() && !hasRoute<ReaderRoute>() } == true
        val undo: (Notice) -> Unit = { notice ->
            notice.change?.let(list::undo)
            notice.draft?.let { nav.navigate(DraftRoute(it.toLong(), isUndone = true)) { launchSingleTop = true } }
        }
        Notices(list, current?.destination?.isWriting == true, undo, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().imePadding().padding(bottom = if (isLow && !isLargeText) 56.dp else 88.dp))
    }
}

/** Opens a conversation of the folder with this [role]: one of Drafts to go on with it, any other to read it. */
private fun conversationRoute(role: FolderRole?, folder: ULong, thread: ULong, message: ULong? = null): Any =
    if (role == FolderRole.DRAFTS) SavedDraftRoute(folder.toLong(), thread.toLong(), message?.toLong()) else ReaderRoute(folder.toLong(), thread.toLong(), message?.toLong())

private val NavDestination.isWriting get() = hasRoute<WriteRoute>() || hasRoute<DraftRoute>() || hasRoute<SavedDraftRoute>() || hasRoute<AnswerRoute>()

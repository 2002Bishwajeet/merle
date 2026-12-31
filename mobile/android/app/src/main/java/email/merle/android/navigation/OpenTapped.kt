package email.merle.android.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.navigation.NavController
import email.merle.android.data.MailRepository
import email.merle.android.data.NoticeTarget
import email.merle.android.list.MailListViewModel
import email.merle.core.MailException
import email.merle.core.NoticeEmail
import kotlinx.coroutines.flow.first

/**
 * Opens what the notification [tapped] is about over a list of its own: its email, or the Inbox once that is gone from
 * its folder. A message being written is put away first; one that can't be stays until its problem is solved.
 */
@Composable
fun OpenTapped(tapped: NoticeTarget?, mail: MailRepository, nav: NavController, list: MailListViewModel) = LaunchedEffect(tapped) {
    if (tapped == null) return@LaunchedEffect
    nav.currentBackStackEntryFlow.first { !it.destination.isWriting }
    list.stopSelecting()
    list.answer(null)
    // Another one, so that no sheet is open over it.
    nav.navigate(MailListRoute) { popUpTo<MailListRoute> { inclusive = true } }
    val email = tapped.email
    if (email != null && mail.holds(email)) {
        nav.navigate(ReaderRoute(email.folder.toLong(), email.thread.toLong(), email.message.toLong()))
    } else {
        list.openInbox(tapped.account)
    }
    mail.tapped.compareAndSet(tapped, null)
}

private suspend fun MailRepository.holds(email: NoticeEmail) = try {
    read { it.conversation(email.folder, email.thread) }.messages.any { it.folder == email.folder }
} catch (_: MailException) {
    false
}

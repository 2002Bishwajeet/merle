package email.merle.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.rememberLazyListState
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

open class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent { MerleTheme { App(viewModel()) } }
    }
}

/** The list, the conversation opened from it, and the notice over both. */
@Composable
fun App(mail: Mail) {
    val list by mail.list.collectAsStateWithLifecycle()
    val reader by mail.reader.collectAsStateWithLifecycle()
    val scroll = rememberLazyListState()
    val notices = remember { SnackbarHostState() }
    val undo = stringResource(R.string.undo)
    LaunchedEffect(list.notice) {
        val notice = list.notice ?: return@LaunchedEffect
        val action = undo.takeIf { notice.change != null }
        val result = notices.showSnackbar(notice.text, action, duration = SnackbarDuration.Long.takeIf { action != null } ?: SnackbarDuration.Short)
        mail.heard(notice)
        if (result == SnackbarResult.ActionPerformed) notice.change?.let(mail::undo)
    }
    BackHandler(reader != null, mail::close)
    Box(Modifier.fillMaxSize().background(Merle.colors.frame)) {
        AnimatedContent(
            reader,
            contentKey = { it?.thread },
            transitionSpec = {
                val towards = if (targetState != null) 1 else -1
                (slideInHorizontally(tween(180)) { towards * it / 8 } + fadeIn(tween(180))) togetherWith
                    (slideOutHorizontally(tween(140)) { -towards * it / 8 } + fadeOut(tween(140)))
            },
        ) { shown ->
            if (shown == null) MailListScreen(list, mail, scroll) else ReaderScreen(shown, mail)
        }
        SnackbarHost(notices, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 80.dp))
    }
}

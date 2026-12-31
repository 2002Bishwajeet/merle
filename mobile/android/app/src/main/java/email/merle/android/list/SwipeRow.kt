package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue.EndToStart
import androidx.compose.material3.SwipeToDismissBoxValue.Settled
import androidx.compose.material3.SwipeToDismissBoxValue.StartToEnd
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import email.merle.android.design.Mark
import kotlinx.coroutines.delay

/** What a swipe over a row does, and whether that [takesAway] the row. */
class Swipe(@param:DrawableRes val icon: Int, val takesAway: Boolean, val act: () -> Unit)

/** A row that does something when it is swiped from its start, and something else from its end. */
@Composable
fun SwipeRow(leading: Swipe?, trailing: Swipe?, modifier: Modifier, content: @Composable () -> Unit) {
    // Not rememberSwipeToDismissBoxState, which is saved: a row brought back by Undo would be swiped away still, and
    // archived again.
    val threshold = SwipeToDismissBoxDefaults.positionalThreshold
    val state = remember { SwipeToDismissBoxState(Settled, threshold) }
    LaunchedEffect(state.settledValue) {
        val swipe = when (state.settledValue) {
            Settled -> null
            StartToEnd -> leading
            EndToStart -> trailing
        } ?: return@LaunchedEffect
        swipe.act()
        // The row is gone by then, unless it couldn't be done.
        if (swipe.takesAway) delay(1_000)
        state.reset()
    }
    SwipeToDismissBox(
        state,
        backgroundContent = {
            val (swipe, side) = when (state.dismissDirection) {
                Settled -> return@SwipeToDismissBox
                StartToEnd -> leading to Alignment.CenterStart
                EndToStart -> trailing to Alignment.CenterEnd
            }
            if (swipe != null) {
                Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.primaryContainer, MaterialTheme.shapes.extraLarge), side) {
                    Mark(swipe.icon, MaterialTheme.colorScheme.onPrimaryContainer, Modifier.padding(horizontal = 24.dp))
                }
            }
        },
        modifier = modifier,
        enableDismissFromStartToEnd = leading != null,
        enableDismissFromEndToStart = trailing != null,
        gesturesEnabled = leading != null || trailing != null,
    ) { content() }
}

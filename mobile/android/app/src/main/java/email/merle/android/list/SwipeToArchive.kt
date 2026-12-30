package email.merle.android.list

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import kotlinx.coroutines.delay

/** A row that archives when it is swiped away. */
@Composable
fun SwipeToArchive(isOn: Boolean, archive: () -> Unit, modifier: Modifier, content: @Composable () -> Unit) {
    // Not rememberSwipeToDismissBoxState, which is saved: a row brought back by Undo would be swiped away still, and
    // archived again.
    val threshold = SwipeToDismissBoxDefaults.positionalThreshold
    val swipe = remember { SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, threshold) }
    LaunchedEffect(swipe.settledValue) {
        if (swipe.settledValue != SwipeToDismissBoxValue.EndToStart) return@LaunchedEffect
        archive()
        // The row is gone by then, unless it couldn't be archived.
        delay(1_000)
        swipe.reset()
    }
    SwipeToDismissBox(
        swipe,
        backgroundContent = {
            if (swipe.dismissDirection == SwipeToDismissBoxValue.EndToStart) {
                Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.primaryContainer, MaterialTheme.shapes.extraLarge), Alignment.CenterEnd) {
                    Mark(R.drawable.ic_archive, MaterialTheme.colorScheme.onPrimaryContainer, modifier = Modifier.padding(end = 24.dp))
                }
            }
        },
        modifier = modifier,
        enableDismissFromStartToEnd = false,
        gesturesEnabled = isOn,
    ) { content() }
}

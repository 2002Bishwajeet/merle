package email.merle.android.list

import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.SheetHeading
import email.merle.android.design.SheetItem
import email.merle.android.design.SheetItems
import email.merle.android.tabs.PRIMARY
import email.merle.core.ListAction

/** Where to move conversations: the Inbox's tabs, of which they are in the one with the id [here], then the folders. */
@Composable
fun MoveSheet(places: Destinations, here: String?, close: () -> Unit, choose: (ListAction) -> Unit) = BottomSheet(stringResource(R.string.move_to), close) {
    if (places.tabs.isNotEmpty()) {
        SheetHeading(stringResource(R.string.tabs))
        SheetItems(
            places.tabs.map { tab ->
                val isHere = tab.id == here
                SheetItem(if (tab.id == PRIMARY) R.drawable.ic_inbox else R.drawable.ic_tag, tab.name, stringResource(R.string.here).takeIf { isHere }, !isHere) { choose(ListAction.File(tab.id)) }
            },
        )
        if (places.folders.isNotEmpty()) SheetHeading(stringResource(R.string.folders), Modifier.padding(top = 16.dp))
    }
    SheetItems(places.folders.map { folder -> SheetItem(folder.icon, folder.title) { choose(ListAction.Move(folder.id)) } })
}

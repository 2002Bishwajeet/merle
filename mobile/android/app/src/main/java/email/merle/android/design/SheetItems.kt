package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

/** A thing to pick in a sheet, with a [note] under it. */
class SheetItem(@param:DrawableRes val icon: Int, val text: String, val note: String? = null, val isEnabled: Boolean = true, val pick: () -> Unit)

/** Things to pick in a sheet that belong together. */
@Composable
fun SheetItems(items: List<SheetItem>, modifier: Modifier = Modifier) = Column(modifier, Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
    items.forEachIndexed { position, item ->
        SegmentedListItem(
            onClick = item.pick,
            shapes = ListItemDefaults.segmentedShapes(position, items.size),
            modifier = Modifier.fillMaxWidth(),
            enabled = item.isEnabled,
            leadingContent = { Mark(item.icon, LocalContentColor.current) },
            supportingContent = item.note?.let { { Text(it) } },
        ) { Text(item.text) }
    }
}

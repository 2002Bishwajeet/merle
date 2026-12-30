package email.merle.android.design

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** A sheet with a title. Its handle, a swipe, a tap outside and Back all close it, unless it [isBusy]. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BottomSheet(title: String, onClose: () -> Unit, isBusy: Boolean = false, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(
        onClose,
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
        sheetGesturesEnabled = !isBusy,
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = !isBusy, shouldDismissOnClickOutside = !isBusy),
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            Text(title, Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp).semantics { heading() }, style = MaterialTheme.typography.titleLarge)
            content()
        }
    }
}

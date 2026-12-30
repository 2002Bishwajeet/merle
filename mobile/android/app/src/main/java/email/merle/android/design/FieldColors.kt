package email.merle.android.design

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

/** Fields are filled, and have a border only while they are typed in or wrong. */
@Composable
fun fieldColors(paper: Color): TextFieldColors {
    val ink = MaterialTheme.colorScheme.onSurface
    return OutlinedTextFieldDefaults.colors(
        focusedContainerColor = paper,
        unfocusedContainerColor = paper,
        errorContainerColor = paper,
        unfocusedBorderColor = Color.Transparent,
        focusedLabelColor = ink,
        unfocusedLabelColor = ink,
        errorLabelColor = ink,
    )
}

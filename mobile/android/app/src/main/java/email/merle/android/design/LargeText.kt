package email.merle.android.design

import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp

/** Text so large that a line holds one thing. */
val isLargeText: Boolean
    @Composable get() = LocalDensity.current.fontScale >= 1.5f

/** [this] at the size of the text beside it. */
val Dp.scaled: Dp
    @Composable get() = this * LocalDensity.current.fontScale.coerceIn(1f, 1.6f)

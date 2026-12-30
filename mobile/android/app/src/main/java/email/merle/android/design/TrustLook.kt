package email.merle.android.design

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import email.merle.android.R
import email.merle.core.TrustTone

val TrustTone.color: Color
    @Composable get() = when (this) {
        TrustTone.GOOD -> MaterialTheme.extendedColors.ok
        TrustTone.UNCHECKED -> MaterialTheme.colorScheme.onSurfaceVariant
        TrustTone.FAILED -> MaterialTheme.colorScheme.error
    }

val TrustTone.icon: Int
    get() = when (this) {
        TrustTone.GOOD -> R.drawable.ic_badge_check
        TrustTone.UNCHECKED -> R.drawable.ic_triangle_alert
        TrustTone.FAILED -> R.drawable.ic_shield_alert
    }

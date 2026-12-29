package email.merle.android

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import email.merle.core.Fact
import email.merle.core.FactKind
import email.merle.core.KeyDecision
import email.merle.core.KeyState
import email.merle.core.Protection
import email.merle.core.SenderKey
import email.merle.core.TrustTone

enum class ProtectionPage { PROTECTION, KEY }

/** The bottom sheet behind the trust line: what protects this email, and the key its sender signs with. */
@Composable
fun ProtectionSheet(
    protection: Protection,
    page: ProtectionPage,
    turnTo: (ProtectionPage) -> Unit,
    close: () -> Unit,
    decide: (SenderKey, KeyDecision) -> Unit,
) {
    val key = protection.key
    if (page == ProtectionPage.KEY && key != null) {
        BottomSheet(stringResource(R.string.review_key), close) {
            FactRow(R.drawable.ic_triangle_alert, Merle.colors.mute, stringResource(R.string.whose_key, key.name), stringResource(R.string.compare_key, key.name))
            KeyCard(key, hasWaves = false, Modifier.padding(top = 24.dp))
            val answer = { decision: KeyDecision ->
                close()
                decide(key, decision)
            }
            Button({ answer(KeyDecision.CHECKED) }, Modifier.padding(top = 16.dp).fillMaxWidth().heightIn(min = 48.dp), shape = RoundedCornerShape(12.dp)) {
                Text(stringResource(R.string.key_matches), style = MaterialTheme.typography.labelLarge)
            }
            TextButton({ answer(KeyDecision.REJECTED) }, Modifier.padding(top = 4.dp).fillMaxWidth().heightIn(min = 48.dp)) {
                Text(stringResource(R.string.key_refused), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, color = Merle.colors.ink)
            }
        }
        return
    }
    BottomSheet(stringResource(R.string.protection_title), close) {
        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            for (fact in protection.facts) FactRow(fact.icon, fact.tone.color, fact.title, fact.detail)
        }
        if (key != null) {
            KeyCard(key, hasWaves = key.state == KeyState.CHECKED, Modifier.padding(top = 24.dp))
            if (key.state != KeyState.CHECKED) {
                EdgeButton({ turnTo(ProtectionPage.KEY) }, Modifier.padding(top = 16.dp)) {
                    Text(stringResource(R.string.review_key), style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

private val Fact.icon: Int
    get() = if (kind == FactKind.ENCRYPTION && tone == TrustTone.GOOD) R.drawable.ic_lock else tone.icon

@Composable
private fun FactRow(@DrawableRes icon: Int, color: Color, title: String, detail: String) =
    Row(Modifier.semantics(mergeDescendants = true) {}, Arrangement.spacedBy(12.dp)) {
        Mark(icon, color)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
            Text(detail, style = MaterialTheme.typography.bodyMedium, color = Merle.colors.mute)
        }
    }

/** A key to read out loud: whose it is, whether it was checked, and its fingerprint. */
@Composable
private fun KeyCard(key: SenderKey, hasWaves: Boolean, modifier: Modifier = Modifier) =
    Box(modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Merle.colors.selected)) {
        val isLarge = isLargeText
        if (hasWaves) Waves(Modifier.align(Alignment.BottomCenter).padding(bottom = 8.dp))
        Column(Modifier.padding(start = 20.dp, top = 16.dp, end = 20.dp, bottom = if (hasWaves) 68.dp else 20.dp)) {
            val checked = key.checkedAt
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(key.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                if (!isLarge) State(key.state)
            }
            if (isLarge) State(key.state)
            Text(
                if (key.state == KeyState.CHECKED && checked != null) stringResource(R.string.checked_on, longDay(checked)) else key.email,
                style = MaterialTheme.typography.bodyMedium,
                color = Merle.colors.mute,
            )
            val spoken = key.groups.joinToString(", ") { it.toList().joinToString(" ") }
            SelectionContainer(Modifier.padding(top = 12.dp)) {
                Text(
                    // Five groups to a line, or two of them in the largest text.
                    key.groups.chunked(if (isLarge) 2 else 5).joinToString("\n") { it.joinToString(" ") },
                    Modifier.semantics { contentDescription = spoken },
                    fontFamily = FontFamily.Monospace,
                    fontSize = 16.sp,
                    lineHeight = 26.sp,
                    softWrap = false,
                )
            }
        }
    }

@Composable
private fun State(state: KeyState) {
    val (icon, word, color) = when (state) {
        KeyState.CHECKED -> Triple(R.drawable.ic_circle_check, R.string.key_checked, Merle.colors.ok)
        KeyState.NOT_CHECKED -> Triple(R.drawable.ic_triangle_alert, R.string.key_not_checked, Merle.colors.mute)
        KeyState.REJECTED -> Triple(R.drawable.ic_shield_alert, R.string.key_not_used, Merle.colors.failed)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        Mark(icon, color, 16.dp)
        Text(stringResource(word), style = MaterialTheme.typography.bodyMedium, color = color)
    }
}

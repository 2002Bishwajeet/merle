package email.merle.android.protection

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.color
import email.merle.android.design.icon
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
            KeyReview(key) { decision ->
                close()
                decide(key, decision)
            }
        }
    } else {
        BottomSheet(stringResource(R.string.protection_title), close) { Facts(protection) { turnTo(ProtectionPage.KEY) } }
    }
}

@Composable
private fun Facts(protection: Protection, review: () -> Unit) = Column {
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        for (fact in protection.facts) FactRow(fact.shownIcon, fact.tone.color, fact.title, fact.detail)
    }
    val key = protection.key ?: return@Column
    KeyCard(key, hasWaves = key.state == KeyState.CHECKED, Modifier.padding(top = 24.dp))
    if (key.state != KeyState.CHECKED) {
        FilledTonalButton(review, ButtonDefaults.shapes(), Modifier.padding(top = 16.dp).fillMaxWidth().heightIn(min = 56.dp)) {
            Text(stringResource(R.string.review_key))
        }
    }
}

private val Fact.shownIcon: Int
    get() = if (kind == FactKind.ENCRYPTION && tone == TrustTone.GOOD) R.drawable.ic_lock else tone.icon

/** Comparing someone's key with them. One that [isNew], as found online, isn't used until it is accepted. */
@Composable
fun KeyReview(key: SenderKey, isNew: Boolean = false, answer: (KeyDecision) -> Unit) = Column {
    FactRow(
        R.drawable.ic_triangle_alert,
        MaterialTheme.colorScheme.onSurfaceVariant,
        stringResource(R.string.whose_key, key.name),
        stringResource(R.string.compare_key, key.name),
    )
    KeyCard(key, hasWaves = false, Modifier.padding(top = 24.dp))
    Button({ answer(KeyDecision.CHECKED) }, ButtonDefaults.shapes(), Modifier.padding(top = 16.dp).fillMaxWidth().heightIn(min = 56.dp)) {
        Text(stringResource(R.string.key_matches))
    }
    if (isNew) {
        TextButton({ answer(KeyDecision.ACCEPTED) }, ButtonDefaults.shapes(), Modifier.padding(top = 4.dp).fillMaxWidth().heightIn(min = 56.dp)) {
            Text(stringResource(R.string.use_unchecked))
        }
    }
    TextButton({ answer(KeyDecision.REJECTED) }, ButtonDefaults.shapes(), Modifier.padding(top = 4.dp).fillMaxWidth().heightIn(min = 56.dp)) {
        Text(stringResource(R.string.key_refused))
    }
}

package email.merle.android.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.PageBar
import email.merle.android.design.PageHeading
import email.merle.android.design.linkStyles
import email.merle.core.IncludedCode
import email.merle.core.includedCode
import email.merle.core.thirdPartyNotices
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val APACHE = "Apache-2.0"

/** What the app itself adds to the Rust side, with its parts: `gradlew :app:dependencies` lists them. */
private val ownLibraries = listOf(
    "AndroidX: Activity, Compose, Core, Lifecycle, Navigation, Room, SQLite, Window, WorkManager" to APACHE,
    "Guava ListenableFuture" to APACHE,
    "Java Native Access" to "Apache-2.0 OR LGPL-2.1-or-later",
    "JetBrains Java Annotations" to APACHE,
    "JSpecify" to APACHE,
    "Kotlin, kotlinx.coroutines, kotlinx.serialization" to APACHE,
)

/** The code Merle is made of, with its licences. */
@Composable
fun LicencesScreen(close: () -> Unit) {
    val (libraries, notices) = produceState<Pair<List<IncludedCode>, List<LicenceNotice>>>(emptyList<IncludedCode>() to emptyList()) {
        value = withContext(Dispatchers.IO) { includedCode() to licenceNotices(thirdPartyNotices()) }
    }.value
    Scaffold(
        topBar = { PageBar(stringResource(R.string.back_to, stringResource(R.string.about)), close) },
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) { bars ->
        val direction = LocalLayoutDirection.current
        val sides = Modifier.padding(start = bars.calculateStartPadding(direction) + 8.dp, top = bars.calculateTopPadding(), end = bars.calculateEndPadding(direction) + 8.dp)
        Surface(sides.fillMaxSize(), MaterialTheme.shapes.extraLarge) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = bars.calculateBottomPadding() + 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                item { PageHeading(stringResource(R.string.licences), stringResource(R.string.licences_line)) }
                items(ownLibraries) { (name, licence) -> Entry(AnnotatedString(name), AnnotatedString(licence)) }
                items(libraries) { Entry(AnnotatedString("${it.name} ${it.version}"), AnnotatedString(it.licence)) }
                items(notices) { Notice(it) }
            }
        }
    }
}

@Composable
private fun Notice(notice: LicenceNotice) {
    val inset = Modifier.padding(horizontal = 24.dp)
    when (notice) {
        is LicenceNotice.Heading -> Text(notice.words, inset.padding(top = 12.dp).semantics { heading() }, style = MaterialTheme.typography.titleMedium)
        is LicenceNotice.Text -> Text(lineOf(notice.words, linkStyles), inset, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        is LicenceNotice.Code -> Entry(lineOf(notice.source, linkStyles), lineOf(notice.licence, linkStyles))
    }
}

@Composable
private fun Entry(name: AnnotatedString, licence: AnnotatedString) = Column(Modifier.padding(horizontal = 24.dp).semantics(mergeDescendants = true) {}) {
    Text(name, style = MaterialTheme.typography.bodyMedium)
    Text(licence, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

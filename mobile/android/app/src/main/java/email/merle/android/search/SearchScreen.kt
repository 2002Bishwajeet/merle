package email.merle.android.search

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.Choices
import email.merle.android.list.title
import email.merle.core.FoundEmail
import email.merle.core.FoundPlace

@Composable
fun SearchScreen(viewModel: SearchViewModel, open: (FoundEmail, FoundPlace) -> Unit, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    SearchContent(state, viewModel.typed) { action ->
        viewModel.on(action)
        when (action) {
            is SearchAction.Open -> action.email.opens?.let { open(action.email, it) }
            SearchAction.Back -> close()
            else -> Unit
        }
    }
}

/** What is searched for, and below it what was found; before anything is typed, the last searches. */
@Composable
fun SearchContent(state: SearchUiState, typed: TextFieldState, onAction: (SearchAction) -> Unit) = Scaffold(
    topBar = {
        Column {
            SearchBar(typed, onAction)
            if (state.found != null && state.folder != null) {
                val everywhere = stringResource(R.string.every_folder)
                val folder = state.folder.title
                Choices(listOf(true, false), state.isEverywhere, { if (it) everywhere else folder }) { onAction(SearchAction.Choose(it)) }
            }
        }
    },
    containerColor = MaterialTheme.colorScheme.surfaceContainer,
) { bars ->
    Box(Modifier.fillMaxSize().padding(top = bars.calculateTopPadding()).navigationBarsPadding().imePadding()) {
        val found = state.found
        when {
            found == null -> RecentSearches(state.recent, onAction)
            found.isNothing -> NothingFound(found, state.folder, onAction)
            else -> FoundEmails(found, onAction)
        }
    }
}

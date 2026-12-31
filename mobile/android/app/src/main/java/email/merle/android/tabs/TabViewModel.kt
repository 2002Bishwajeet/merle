package email.merle.android.tabs

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.data.MailRepository
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.MailException
import email.merle.core.MailRule
import email.merle.core.Person
import email.merle.core.typedPeople
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** How long the typing rests before the Inbox is asked. */
private const val PAUSE = 300L

/** One [tab] of the Inbox: its name, whether it learns, and for one of the user's own the rules that send mail to it. */
class TabViewModel(private val mail: MailRepository, val tab: String) : ViewModel() {
    private val _uiState = MutableStateFlow(TabUiState())
    val uiState: StateFlow<TabUiState> = _uiState.asStateFlow()

    /** The rule being typed in each field, which isn't kept yet. */
    val typed = RuleKind.entries.associateWith { TextFieldState() }

    /** One edit after the other: leaving a field to remove a rule keeps what was typed in it first. */
    private val editing = Mutex()

    /** One read after the other: an older one never replaces a newer. */
    private val loading = Mutex()

    init {
        attempt { load() }
        viewModelScope.launch { mail.changed.collect { attempt { load() } } }
        for ((kind, field) in typed) {
            viewModelScope.launch { snapshotFlow { field.text.toString() }.drop(1).collect { _uiState.update { it.copy(refusals = it.refusals - kind) } } }
        }
        viewModelScope.launch {
            // The mail of another tab above can change how much is left for this one.
            val own = uiState.map { it.settings?.takeIf { its -> its.own } }.filterNotNull().distinctUntilChanged { old, new -> old.rules == new.rules && old.conversations == new.conversations }
            combine(own, snapshotFlow { RuleKind.entries.mapNotNull(::ruleOf) }) { settings, typed -> settings.rules + typed }.collectLatest { rules ->
                if (_uiState.value.belonging != null) delay(PAUSE)
                try {
                    val count = mail.wouldHold(tab, rules)
                    _uiState.update { it.copy(belonging = count) }
                } catch (_: MailException) {
                    // What is typed can't be a rule yet.
                }
            }
        }
    }

    private suspend fun load() = loading.withLock {
        val (settings, people) = mail.read { store ->
            val settings = store.tabSettings().firstOrNull { it.id == tab }
            settings to buildMap<MailRule, Person> { for (rule in settings?.rules.orEmpty()) if (rule is MailRule.From) rule.person?.let { put(rule, it) } }
        }
        if (settings != null) _uiState.update { it.copy(settings = settings, people = people) }
    }

    suspend fun rename(name: String) = mail.change { it.renameTab(tab, name) }

    fun learn(learns: Boolean) {
        _uiState.update { it.copy(settings = it.settings?.copy(learns = learns)) }
        attempt {
            try {
                mail.change { it.setTabLearns(tab, learns) }
            } finally {
                load()
            }
        }
    }

    /** Keeps what is typed in the field of this [kind] as a rule. */
    fun add(kind: RuleKind) = edit {
        val rule = ruleOf(kind) ?: return@edit
        val field = typed.getValue(kind)
        val words = field.text.toString()
        try {
            changeRules { it + rule }
            if (field.text.toString() == words) field.clearText()
        } catch (error: MailException) {
            // Whoever left is told over the next screen.
            if (isLeft) throw error
            if (field.text.toString() == words) _uiState.update { it.copy(refusals = it.refusals + (kind to error.words)) }
        }
    }

    fun remove(rule: MailRule) = edit { changeRules { it - rule } }

    /** Goes by the rules that are kept: those on screen can be older. */
    private suspend fun changeRules(change: (List<MailRule>) -> List<MailRule>) = mail.change { store ->
        store.setTabRules(tab, change(store.tabSettings().firstOrNull { it.id == tab }?.rules.orEmpty()))
    }

    private var isLeft = false

    /** Keeps what was being typed: going back takes the field away with the focus still in it. */
    fun leave() {
        isLeft = true
        for (kind in RuleKind.entries) add(kind)
    }

    /** What is being typed is given up, with the tab. */
    fun giveUp() = typed.values.forEach(TextFieldState::clearText)

    /** Does [work] to its end, though the tab is left. */
    private fun edit(work: suspend () -> Unit) = attempt {
        withContext(NonCancellable) {
            editing.withLock {
                work()
                load()
            }
        }
    }

    private fun ruleOf(kind: RuleKind): MailRule? {
        val words = typed.getValue(kind).text.trim().toString()
        if (words.isEmpty()) return null
        return when (kind) {
            RuleKind.FROM -> MailRule.From(words, null)
            RuleKind.SUBJECT -> MailRule.Subject(words)
            RuleKind.LIST -> MailRule.List(words)
        }
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)
}

/** Who it is about, unless that is a whole domain. */
private val MailRule.From.person
    get() = if ('@' in address) typedPeople(emptyList(), address, true).people.firstOrNull()?.let { it.copy(name = name ?: it.name, initial = (name ?: it.name).take(1).uppercase()) } else null

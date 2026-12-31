package email.merle.android.data

import email.merle.core.AccountDetails
import email.merle.core.AnswerKind
import email.merle.core.AttachedFile
import email.merle.core.Chosen
import email.merle.core.FileDownload
import email.merle.core.InvitationAnswer
import email.merle.core.Leaving
import email.merle.core.ListAction
import email.merle.core.Looks
import email.merle.core.MailAccount
import email.merle.core.MailException
import email.merle.core.MailNotice
import email.merle.core.MailRule
import email.merle.core.MailSearch
import email.merle.core.MailStore
import email.merle.core.OpenedMessage
import email.merle.core.SearchResults
import email.merle.core.ServerForm
import email.merle.core.Servers
import email.merle.core.SyncNews
import email.merle.core.SyncWatcher
import email.merle.core.Syncing
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import email.merle.core.Writing
import email.merle.core.checkForm
import email.merle.core.checkPassword
import java.io.File
import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

private const val ATTACHING = "attaching-"

/** How long after a failure to wake what was snoozed it is tried again. */
private const val WAKE_AGAIN_SECONDS = 10L

/** How long looking for new mail may take, with the app closed. */
private const val CHECK_SECONDS = 30u

private const val SWITCHES = "switches"
private const val HIDES_MAIL = "hidesMail"

/**
 * The mail in [directory], open for as long as the app runs. Every call into the Rust side blocks, so none is made on
 * the main thread, and what waits for a server doesn't hold up what reads the store.
 */
open class MailRepository(
    private val directory: File,
    private val passwords: Passwords = Passwords(directory),
    private val key: () -> ByteArray = StoreKey(File(directory, "key"))::load,
    private val prepare: (MailStore) -> Unit = {},
    private val copies: FileCopies = FileCopies(File(directory, "opened")),
    val notifications: Notifications? = null,
    private val plan: (CheckPlan) -> Unit = {},
) {
    private val opening = Mutex()
    private var store: MailStore? = null
    private val preferences = Preferences(File(directory, "preferences"))
    private val syncing = ConcurrentHashMap<ULong, Mutex>()

    /** For what has to be done though whoever asked for it is gone. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** The sync of each account that has one. */
    private val running = ConcurrentHashMap<ULong, Syncing>()
    private val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Says that mail changed, by the user or by a sync; once for changes that come faster than they are heard. */
    val changed: SharedFlow<Unit> = changes.asSharedFlow()

    private val notices = Channel<Notice>(8, BufferOverflow.DROP_OLDEST)

    /** What happened while nobody was asking, as a change the server didn't take. It waits for a screen to tell it. */
    val told: Flow<Notice> = notices.receiveAsFlow()

    private val snoozes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    private val handedOver = MutableStateFlow(emptyMap<ULong, Instant>())

    /** The messages handed over to be sent, until they went out or came back, and until when each can be undone. */
    val sending: StateFlow<Map<ULong, Instant>> = handedOver.asStateFlow()

    private val beingHandedOver = MutableStateFlow(0)

    /** How many messages are being handed over, which can take a while: their files are copied first. */
    val handingOver: StateFlow<Int> = beingHandedOver.asStateFlow()

    private val cameBack = MutableStateFlow(emptyList<Unsent>())

    /** The messages that weren't sent, until they are opened. */
    val unsent: StateFlow<List<Unsent>> = cameBack.asStateFlow()

    private val shownLooks = MutableStateFlow(preferences.looks)

    /** How the app looks, from the first frame on. */
    val looks: StateFlow<Looks> = shownLooks.asStateFlow()

    private val choosing = Mutex()

    private val mailHidden = MutableStateFlow(preferences.load(SWITCHES)[HIDES_MAIL] == "true")

    /** Whether the app switcher shows no mail. */
    val hidesMail: StateFlow<Boolean> = mailHidden.asStateFlow()

    /** Whether the app is in front, where nothing is told of by a notification. */
    @Volatile private var isInFront = false
    private val facing = Mutex()

    /** The notification that was tapped last, until what it is about is open. */
    val tapped = MutableStateFlow<NoticeTarget?>(null)

    open suspend fun <T> read(work: (MailStore) -> T): T = withContext(Dispatchers.IO) { work(opened()) }

    /** Does [work] and says so, even when whoever asked for it is gone by then. The running syncs take it to the servers. */
    suspend fun <T> change(work: (MailStore) -> T): T = read { store ->
        try {
            work(store)
        } finally {
            running.values.forEach(Syncing::wake)
            changes.tryEmit(Unit)
        }
    }

    /** Signs in to both servers, then keeps the account and its password. */
    open suspend fun signIn(email: String, password: String, servers: Servers): ULong = read { store ->
        val known = store.accounts().map(MailAccount::id)
        val account = store.addAccount(email, password, servers)
        try {
            passwords.save(account, password)
        } catch (error: Exception) {
            if (account !in known) store.removeAccount(account)
            throw error
        }
        account
    }

    /** Signs in to an account's own servers again, with a new password that is then kept. */
    suspend fun signInAgain(account: ULong, password: String) = read { store ->
        store.signInAgain(account, password)
        passwords.save(account, password)
    }

    /** Signs in to an account's servers with the password this phone has. */
    suspend fun testConnection(account: ULong) = read { store ->
        val password = passwords.load(account).orEmpty()
        checkPassword(password)
        store.signInAgain(account, password)
    }

    /** Has [account] use the servers of [form], with the password [typed] or, without one, that it has. Its sync has ended. */
    suspend fun changeServers(account: AccountDetails, typed: String, form: ServerForm) = alone(account.id) { store ->
        val password = typed.ifEmpty { passwords.load(account.id).orEmpty() }
        val gone = store.changeServers(account.id, password, checkForm(account.email, password, form, account.servers))
        notifications?.takeAway(gone)
        if (typed.isNotEmpty()) passwords.save(account.id, typed)
    }

    /** Takes [account], its mail, its password and its notifications off this phone. Its sync has ended. */
    suspend fun removeAccount(account: ULong) = alone(account) { store ->
        // From then on all that is on its way is among what is scheduled.
        store.sendUndoableNow()
        store.removeAccount(account)
        try {
            passwords.remove(account)
        } finally {
            notifications?.takeAwayAllOf(account)
            val left = store.scheduled().flatMap { group -> group.messages.map(ThreadSummary::id) }
            handedOver.update { sending -> sending.filterKeys(left::contains) }
            cameBack.update { all -> all.filter { it.account != account } }
        }
    }

    /** Does [work] once [account] has no sync, and before it gets another. */
    private suspend fun alone(account: ULong, work: (MailStore) -> Unit) = syncing.getOrPut(account, ::Mutex).withLock { change(work) }

    /**
     * Keeps [account] in step with its server until it is cancelled, and tells [hear] how it goes. An account has one at a
     * time: another waits until the last has stopped.
     */
    suspend fun sync(account: ULong, hear: (SyncNews) -> Unit) = syncing.getOrPut(account, ::Mutex).withLock {
        val news = Channel<SyncNews>(Channel.UNLIMITED)
        // Until it is known who is in front, new mail would be told of by a notification.
        facing.withLock {}
        try {
            read { running[account] = it.startSync(account, passwords.load(account), Feed(news, ::tellOf)) }
            for (one in news) {
                heard(one, account)
                hear(one)
            }
        } finally {
            withContext(NonCancellable + Dispatchers.IO) {
                running.remove(account)?.stop()
            }
        }
    }

    /** Keeps up with what a server did to the mail of [account], and to what was sent from it. */
    private fun heard(news: SyncNews, account: ULong) {
        when (news) {
            is SyncNews.Inbox, is SyncNews.Changed, is SyncNews.InStep, is SyncNews.Sent, is SyncNews.Queued, is SyncNews.NotSent -> changes.tryEmit(Unit)
            else -> Unit
        }
        if (news is SyncNews.Sent) forget(news.draft)
        if (news is SyncNews.NotSent) {
            forget(news.draft)
            cameBack.update { it + Unsent(news.draft, news.words, account) }
        }
    }

    /** Shows the notifications of new mail, which Rust says once, and takes back those that no longer hold. */
    private fun tellOf(raise: List<MailNotice>, withdraw: List<ULong>) {
        notifications?.takeAway(withdraw)
        raise.forEach { notifications?.show(it) }
    }

    /** Says whether the app [isInFront], one after the other, though whoever says so may be gone by then. */
    fun isInFront(isInFront: Boolean) {
        this.isInFront = isInFront
        scope.attempt({}) { facing.withLock { read { notifications?.takeAway(it.setInFront(isInFront, zone)) } } }
    }

    /** Looks once for new mail of every account while the app is closed, sends what is due, and tells of both. */
    suspend fun check() {
        if (isInFront) return
        val accounts = read { it.accounts() }
        supervisorScope { for (account in accounts) attempt({}) { check(account.id) } }
        planChecks()
    }

    private suspend fun check(account: ULong) {
        // Beside a sync it would find nothing. One goes on for a while after the app was left, and tells of new mail itself.
        syncing.getOrPut(account, ::Mutex).withLock {}
        facing.withLock {}
        if (isInFront) return
        read { store ->
            val checked = store.checkMail(account, passwords.load(account), CHECK_SECONDS, zone)
            tellOf(checked.raise, checked.withdraw)
            val tells = store.noticeSettings().on
            for (news in checked.sending) {
                heard(news, account)
                if (tells) notifications?.show(news, account)
            }
            changes.tryEmit(Unit)
        }
    }

    /** Plans the checks while the app is closed: for notifications, and for the messages that wait to be sent. */
    suspend fun planChecks() = read { store ->
        val tells = notifications?.isAllowed == true && store.noticeSettings().on && store.accounts().isNotEmpty()
        val now = Instant.now()
        val leaving = store.scheduled().map { (it.leaving as? Leaving.At)?.at ?: now }
        val times = leaving.filter { it > now } + listOfNotNull(if (tells) store.quietEnds(zone) else null)
        plan(CheckPlan(isRegular = tells || leaving.any { it <= now }, at = times.minOrNull()))
    }

    private val zone: String get() = ZoneId.systemDefault().id

    /** Checks every folder for new mail now. */
    suspend fun checkNow() = withContext(Dispatchers.IO) { running.values.forEach(Syncing::refresh) }

    /**
     * Counts [draft] among what is being sent, and says so before the sync hears of it: its "Sent" comes after this. It can
     * be undone before it [leaves].
     */
    private fun handedOver(draft: ULong, leaves: Instant? = null) {
        handedOver.update { it + (draft to (leaves ?: Instant.now())) }
        tell(sending(draft, leaves))
    }

    /** Does [work], which hands a message over to be sent. Until it has, the app isn't done off the screen. */
    suspend fun <T> handOver(work: suspend () -> T): T {
        beingHandedOver.update { it + 1 }
        try {
            return work()
        } finally {
            beingHandedOver.update { it - 1 }
        }
    }

    /** Shows what the user should be told once, over whichever screen is there. */
    fun tell(notice: Notice) {
        notices.trySend(notice)
    }

    fun tell(words: Words) = tell(Notice(words))

    open suspend fun openMessage(id: ULong, loadImages: Boolean): OpenedMessage = read { it.openMessage(id, loadImages) }

    /** Gets the text of an email that isn't here yet. */
    open suspend fun download(message: ULong, account: ULong) = read { it.download(message, passwords.load(account)) }

    /**
     * Copies [file] of [message] [to] a place of its own, which the caller deletes however this ends. False when
     * [progress] was stopped. Being cancelled stops it too.
     */
    suspend fun copy(file: AttachedFile, message: ULong, account: ULong, to: File, progress: FileDownload): Boolean = onCancel(progress::stop) {
        read { store ->
            to.parentFile?.mkdirs()
            store.saveAttachment(message, file.id, to.path, passwords.load(account), progress)
        }
    }

    /** Where a copy of [file] can go. */
    fun place(file: AttachedFile): File = copies.place(file.name)

    suspend fun delete(copy: File) = withContext(NonCancellable + Dispatchers.IO) { copies.delete(copy) }

    /** Has [copy] deleted once the user is back from the app that opens it. */
    fun lend(copy: File) = copies.lend(copy)

    suspend fun takeBackCopies() = withContext(Dispatchers.IO) { copies.takeBack() }

    /** Hands the answer to the invitation in [message] over to be sent. */
    open suspend fun answerInvitation(message: ULong, answer: InvitationAnswer) = handOver {
        change { store -> handedOver(store.answerInvitation(message, answer)) }
    }

    /** Leaves the list [message] came from, which can take a server's time, and gives what to say then. */
    suspend fun unsubscribe(message: ULong): String = change { it.unsubscribe(message) }

    /** Does [action] with those of [chosen] that it can be done with, which the [Undoable] names. */
    open suspend fun act(chosen: List<Chosen>, action: ListAction): Undoable = change { store ->
        store.actOn(chosen, action).also { if (action is ListAction.Snooze) snoozes.tryEmit(Unit) }
    }

    /** Brings a conversation back now that was put off. */
    suspend fun unsnooze(folder: ULong, thread: ULong): Undoable = change { store -> store.unsnooze(folder, thread).also { snoozes.tryEmit(Unit) } }

    /** How many conversations of the Inbox [tab] would have with these [rules]. */
    open suspend fun wouldHold(tab: String, rules: List<MailRule>): ULong = read { it.tabWouldHold(tab, rules) }

    suspend fun preferences(group: String): Map<String, String> = withContext(Dispatchers.IO) { preferences.load(group) }

    /** Shows [looks] at once, and keeps them. */
    suspend fun choose(looks: Looks) {
        shownLooks.value = looks
        // Whoever chose may leave right after. What was chosen meanwhile is kept with it.
        withContext(NonCancellable) {
            choosing.withLock {
                read { store ->
                    try {
                        val chosen = shownLooks.value
                        store.setAppearance(chosen.appearance)
                        store.setAccent(chosen.accent)
                        store.setDensity(chosen.density)
                    } catch (error: Exception) {
                        shownLooks.value = store.looks()
                        throw error
                    } finally {
                        preferences.looks = store.looks()
                    }
                }
            }
        }
    }

    suspend fun hideMail(hides: Boolean) {
        setPreferences(SWITCHES, mapOf(HIDES_MAIL to "$hides"))
        mailHidden.value = hides
    }

    suspend fun setPreferences(group: String, values: Map<String, String>) {
        withContext(Dispatchers.IO) { preferences.save(group, values) }
        changes.tryEmit(Unit)
    }

    open suspend fun undo(change: Undoable): Unit = change { store ->
        store.undo(change)
        snoozes.tryEmit(Unit)
    }

    /** Brings back what was snoozed as it falls due, until it is cancelled. What goes wrong is told once, and tried again. */
    suspend fun wakeSnoozed(): Unit = snoozes.onSubscription { emit(Unit) }.collectLatest {
        var isTold = false
        while (true) {
            val next = try {
                change(MailStore::wakeSnoozed) ?: break
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                if (!isTold) tell(error.words)
                isTold = true
                Instant.now().plusSeconds(WAKE_AGAIN_SECONDS)
            }
            // The clock may be a little behind the timer.
            delay(Duration.between(Instant.now(), next).toMillis().coerceAtLeast(0) + 1)
        }
    }

    /** The answer to [message]. A forward gets the files that are still on the server. */
    suspend fun answer(message: ULong, kind: AnswerKind, account: ULong): Writing = read { store ->
        val password = if (kind == AnswerKind.FORWARD) runCatching { passwords.load(account) }.getOrNull() else null
        store.answer(message, kind, password)
    }

    /** Goes on with the message being written that has this [id]. */
    suspend fun openDraft(id: ULong): Writing = read { store ->
        try {
            store.openDraft(id)
        } catch (gone: MailException.Gone) {
            forget(id)
            throw gone
        }
    }

    /** Hands the message being written over to be sent, now or [at] a time, and gives when it goes. */
    suspend fun send(writing: Writing, at: Instant? = null): Instant =
        change { writing.send(at).also { leaves -> if (at == null) handedOver(writing.draft().id, leaves) } }

    /** Sends the message [draft], which waited for its time. */
    suspend fun sendNow(draft: ULong) = handOver {
        change { store ->
            store.sendAt(draft, null)
            handedOver(draft)
        }
    }

    /** Sends the message [draft], which was handed over before, [at] another time. */
    suspend fun reschedule(draft: ULong, at: Instant) = change { store ->
        store.sendAt(draft, at)
        forget(draft)
    }

    suspend fun deleteScheduled(draft: ULong) = change { store ->
        store.deleteScheduled(draft)
        forget(draft)
    }

    /** Whether [draft] waits to be sent, once the app was left: from then on nothing sent can be undone. */
    suspend fun isLeaving(draft: ULong): Boolean = change { store ->
        store.sendUndoableNow()
        store.scheduled().any { group -> group.messages.any { it.id == draft } }
    }

    /** Whether a message is on its way, or due while the server [isReachable]: one of an earlier run of the app too. */
    suspend fun isSending(isReachable: Boolean): Boolean = read { it.isSending(isReachable) }

    /** Ends the time to undo of what was sent, also by an earlier run of the app. */
    suspend fun sendUndoableNow() {
        val now = Instant.now()
        handedOver.update { all -> all.mapValues { (_, leaves) -> minOf(leaves, now) } }
        change(MailStore::sendUndoableNow)
    }

    /** Asks online for a key of [email], which can take half a minute, and gives what to say when nothing new came of it. */
    open suspend fun findKey(email: String): String? = read { it.findKey(email) }

    /**
     * Searches for [text] in [folder], or else in every folder, and hands the search to [use] with the scope for every
     * call on it. It goes on until it is cancelled, which ends what a server is being asked. False when nothing typed
     * yet can be searched for.
     */
    open suspend fun search(text: String, folder: ULong?, use: suspend CoroutineScope.(MailSearch) -> Unit): Boolean {
        // Not lost when it is cancelled over this: the search is let go of below.
        val search = withContext(NonCancellable) { read { it.search(text, folder) } }
        try {
            currentCoroutineContext().ensureActive()
            if (search != null) onCancel(search::stop) {
                use(search)
                awaitCancellation()
            }
        } finally {
            // No call on it is running any more: the scope waited for them.
            withContext(NonCancellable + Dispatchers.IO) { search?.close() }
        }
        return search != null
    }

    /** Asks the server of [account] for more of what [search] looks for, which can take minutes. */
    open suspend fun askServer(search: MailSearch, account: ULong): SearchResults = read { search.askServer(account, passwords.load(account)) }

    /** Forgets how the sending of [draft] went, and gives why it came back if it did. */
    fun forget(draft: ULong): String? {
        notifications?.takeAwayNewsOf(draft)
        handedOver.update { it - draft }
        return cameBack.getAndUpdate { all -> all.filter { it.draft != draft } }.find { it.draft == draft }?.reason
    }

    /** Attaches a copy of [picked] to the message being written. */
    suspend fun attach(writing: Writing, picked: PickedFile) {
        read {
            val copy = File(directory, "$ATTACHING${UUID.randomUUID()}")
            val name = runCatching { picked.name }
            try {
                name.mapCatching { picked.copyTo(copy) }.onFailure { copy.delete() }
                // Where there is no copy, the Rust side says that the file can't be read.
                writing.attach(name.getOrDefault("the file"), copy.path)
            } finally {
                copy.delete()
            }
        }
    }

    private suspend fun opened(): MailStore = opening.withLock {
        store ?: run {
            directory.mkdirs()
            // Copies the app was ended over.
            directory.listFiles { file -> file.name.startsWith(ATTACHING) }?.forEach(File::delete)
            copies.deleteAll()
            val opened = MailStore.open(File(directory, "mail.db").path, key())
            passwords.removeAll(but = opened.accounts().map(MailAccount::id))
            prepare(opened)
            val looks = opened.looks()
            if (looks != shownLooks.value) preferences.looks = looks
            shownLooks.value = looks
            opened.also { store = it }
        }
    }
}

/** Does [work], and has [stop] end what it blocks on as soon as it is cancelled. */
private suspend fun <T> onCancel(stop: () -> Unit, work: suspend CoroutineScope.() -> T): T = coroutineScope {
    val stopping = launch(start = CoroutineStart.UNDISPATCHED) {
        try {
            awaitCancellation()
        } finally {
            withContext(NonCancellable + Dispatchers.IO) { stop() }
        }
    }
    try {
        work()
    } finally {
        stopping.cancel()
    }
}

/** Hands a sync's news on in order, from the sync's own thread, and has the notifications shown at once: they are told once. */
private class Feed(private val news: Channel<SyncNews>, private val tellOf: (List<MailNotice>, List<ULong>) -> Unit) : SyncWatcher {
    override fun heard(news: SyncNews) {
        if (news is SyncNews.Notices) tellOf(news.raise, news.withdraw) else this.news.trySend(news)
    }
}

package email.merle.android

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import email.merle.core.Servers
import java.io.IOException
import java.net.InetAddress
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import kotlin.concurrent.thread

/**
 * An IMAP and an SMTP server on this phone that take one [password], until it is changed. The inbox is empty until something is put in it, and can
 * be searched for a word of a subject. Of a message only its header is there, unless it is among the [letters]. Any message can be sent, but none to refused@example.org. Debug builds take their self-signed certificate on 127.0.0.1.
 */
class FakeMailServer(@Volatile var password: String) : AutoCloseable {
    private val connected = AtomicInteger()
    private val imap = serve("* OK [CAPABILITY IMAP4rev1] ready", connected) { line ->
        val (tag, command) = line.split(" ", limit = 3)
        when (command.uppercase()) {
            "CAPABILITY" -> "* CAPABILITY IMAP4rev1\r\n$tag OK done"
            "LOGIN" -> if (password in line) "$tag OK [CAPABILITY IMAP4rev1] signed in" else "$tag NO [AUTHENTICATIONFAILED] wrong password"
            "LOGOUT" -> "* BYE\r\n$tag OK done"
            "LIST" -> "* LIST () \"/\" INBOX\r\n$tag OK done"
            "SELECT", "EXAMINE" -> "* ${inbox.size} EXISTS\r\n* FLAGS (\\Seen)\r\n* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT ${inbox.size + 1}] next\r\n$tag OK done"
            "UID" -> uid(line) + "$tag OK done"
            "NOOP" -> "$tag OK done"
            else -> "$tag BAD this server doesn't know $command"
        }
    }
    private val smtp = serve("220 ready") { line ->
        val message = arriving.get()
        when {
            message != null && line != "." -> null.also { message.append(line).append('\n') }
            message != null -> "250 taken".also {
                hold.await()
                arriving.remove()
                sent += message.toString()
            }
            line.startsWith("EHLO", ignoreCase = true) -> "250-fake\r\n250 AUTH PLAIN LOGIN"
            line.startsWith("AUTH", ignoreCase = true) -> "235 signed in"
            line.startsWith("DATA", ignoreCase = true) -> "354 go on".also { arriving.set(StringBuilder()) }
            "refused@example.org" in line -> "550 5.1.1 nobody here has that address"
            else -> "250 fine"
        }
    }

    /** The subjects of what is in the inbox, all from Ada and the last the newest. The first has UID 1. */
    val inbox = CopyOnWriteArrayList<String>()

    /** The UIDs of those marked as junk where they are. */
    val junk = CopyOnWriteArraySet<Int>()

    /** What there is of the messages with these UIDs besides the header. */
    val letters = ConcurrentHashMap<Int, ServedLetter>()

    @Volatile private var chunks = CountDownLatch(0)

    /** From now on only the first chunk of a file is given, until that is counted down. */
    fun filesStall() = CountDownLatch(1).also { chunks = it }

    private val chunksOfFiles = AtomicInteger()

    /** How many chunks of a file were asked for. */
    val chunksAsked: Int get() = chunksOfFiles.get()

    /** What was searched for. */
    val searched = CopyOnWriteArrayList<String>()

    @Volatile private var searches = CountDownLatch(0)

    /** From now on no search is answered, until that is counted down. */
    fun searchesStall() = CountDownLatch(1).also { searches = it }

    private fun uid(line: String): String {
        val (_, _, command, rest) = line.split(" ", limit = 4)
        val everything = inbox.withIndex().map { (index, subject) -> index + 1 to subject }
        return when {
            command == "FETCH" -> {
                val asked = rest.substringBefore(" ").split(",").map { part ->
                    val (from, to) = part.split(":").let { it.first() to it.last() }
                    from.toInt()..(to.toIntOrNull() ?: inbox.size)
                }
                everything.filter { (uid, _) -> asked.any { uid in it } }.joinToString("") { (uid, subject) ->
                    letters[uid]?.takeIf { "ENVELOPE" !in rest }?.let { served(uid, it, rest) } ?: fetched(uid, subject)
                }
            }
            command != "SEARCH" -> ""
            rest == "ALL" -> "* SEARCH ${everything.joinToString(" ") { "${it.first}" }}\r\n"
            else -> {
                searched += rest
                searches.await()
                "* SEARCH ${everything.filter { (_, subject) -> subject.split(" ").any { it.lowercase() in rest.lowercase() } }.joinToString(" ") { "${it.first}" }}\r\n"
            }
        }
    }

    private fun served(uid: Int, letter: ServedLetter, asked: String): String {
        val sections = SECTION.findAll(asked).map { found ->
            val (section, from, most) = found.destructured
            if (from.isNotEmpty()) chunksOfFiles.incrementAndGet()
            if (from.isNotEmpty() && from != "0") chunks.await()
            val content = letter.sections.getValue(section).let { if (from.isEmpty()) it else it.drop(from.toInt()).take(most.toInt()) }
            " BODY[$section]${if (from.isEmpty()) "" else "<$from>"} {${content.length}}\r\n$content"
        }
        return "* $uid FETCH (UID $uid RFC822.SIZE ${letter.size} BODYSTRUCTURE ${letter.structure}${sections.joinToString("")})\r\n"
    }

    private fun fetched(uid: Int, subject: String): String {
        val ada = "((\"Ada Lovelace\" NIL \"ada\" \"example.org\"))"
        val date = "Tue, 29 Dec 2026 %02d:%02d:00 +0000".format(uid / 60, uid % 60)
        return "* $uid FETCH (UID $uid FLAGS (${if (uid in junk) "\$Junk" else ""}) ENVELOPE (\"$date\" \"$subject\" $ada $ada $ada NIL NIL NIL NIL \"<$uid@fake>\") BODY[HEADER.FIELDS (REFERENCES)] {2}\r\n\r\n)\r\n"
    }

    /** The message a client is sending; each client has its own thread. */
    private val arriving = ThreadLocal<StringBuilder?>()

    @Volatile private var hold = CountDownLatch(0)

    /** From now on no message is taken, until the answer is counted down. */
    fun stalls() = CountDownLatch(1).also { hold = it }

    /** The messages that were sent, as they arrived. */
    val sent = CopyOnWriteArrayList<String>()

    val servers = Servers("127.0.0.1", imap.localPort.toUShort(), "bea", "127.0.0.1", smtp.localPort.toUShort(), false, "bea")

    /** How many are connected over IMAP now. */
    val imapClients: Int get() = connected.get()

    private fun serve(greeting: String, clients: AtomicInteger = AtomicInteger(), answer: (String) -> String?): SSLServerSocket {
        val server = tls.serverSocketFactory.createServerSocket(0, 5, InetAddress.getByName("127.0.0.1")) as SSLServerSocket
        thread(isDaemon = true) {
            while (true) {
                val client = try { server.accept() } catch (_: IOException) { break }
                thread(isDaemon = true) {
                    clients.incrementAndGet()
                    try {
                        client.use {
                            val output = client.getOutputStream()
                            fun say(words: String) = output.run { write("$words\r\n".toByteArray()); flush() }
                            say(greeting)
                            client.getInputStream().bufferedReader().forEachLine { line -> answer(line)?.let(::say) }
                        }
                    } catch (_: IOException) {
                        // The app hung up.
                    } finally {
                        clients.decrementAndGet()
                    }
                }
            }
        }
        return server
    }

    /** From now on nobody can connect to send. */
    fun takesNoMail() = smtp.close()

    override fun close() {
        imap.close()
        smtp.close()
    }

    private companion object {
        const val ALIAS = "test-mail-server"
        val SECTION = Regex("""BODY\.PEEK\[([^]]*)](?:<(\d+)\.(\d+)>)?""")

        val tls: SSLContext by lazy {
            val keys = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            if (!keys.containsAlias(ALIAS)) {
                val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                    .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256)
                    .build()
                KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply { initialize(spec) }.generateKeyPair()
            }
            val managers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm()).apply { init(keys, null) }
            SSLContext.getInstance("TLS").apply { init(managers.keyManagers, null, null) }
        }
    }
}

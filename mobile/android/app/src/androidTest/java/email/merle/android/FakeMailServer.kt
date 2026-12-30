package email.merle.android

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.IOException
import java.net.InetAddress
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import kotlin.concurrent.thread

/**
 * An IMAP and an SMTP server on this phone that take one password and have an empty inbox. Debug builds take their self-signed
 * certificate on 127.0.0.1.
 */
class FakeMailServer(private val password: String) : AutoCloseable {
    private val isClosed = AtomicBoolean()
    private val connected = AtomicInteger()
    private val imap = serve("* OK [CAPABILITY IMAP4rev1] ready", connected) { line ->
        val (tag, command) = line.split(" ", limit = 3)
        when (command.uppercase()) {
            "CAPABILITY" -> "* CAPABILITY IMAP4rev1\r\n$tag OK done"
            "LOGIN" -> if (password in line) "$tag OK [CAPABILITY IMAP4rev1] signed in" else "$tag NO [AUTHENTICATIONFAILED] wrong password"
            "LOGOUT" -> "* BYE\r\n$tag OK done"
            "LIST" -> "* LIST () \"/\" INBOX\r\n$tag OK done"
            "SELECT", "EXAMINE" -> "* 0 EXISTS\r\n* FLAGS (\\Seen)\r\n* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT 1] next\r\n$tag OK done"
            "UID", "NOOP" -> "$tag OK done"
            else -> "$tag BAD this server doesn't know $command"
        }
    }
    private val smtp = serve("220 ready") { line ->
        when (line.substringBefore(' ').uppercase()) {
            "EHLO" -> "250-fake\r\n250 AUTH PLAIN LOGIN"
            "AUTH" -> "235 signed in"
            else -> "250 fine"
        }
    }

    val imapPort: Int get() = imap.localPort
    val smtpPort: Int get() = smtp.localPort

    /** How many are connected over IMAP now. */
    val imapClients: Int get() = connected.get()

    private fun serve(greeting: String, clients: AtomicInteger = AtomicInteger(), answer: (String) -> String): SSLServerSocket {
        val server = tls.serverSocketFactory.createServerSocket(0, 5, InetAddress.getByName("127.0.0.1")) as SSLServerSocket
        thread(isDaemon = true) {
            while (!isClosed.get()) {
                val client = try { server.accept() } catch (_: IOException) { break }
                thread(isDaemon = true) {
                    clients.incrementAndGet()
                    try {
                        client.use {
                            val output = client.getOutputStream()
                            fun say(words: String) = output.run { write("$words\r\n".toByteArray()); flush() }
                            say(greeting)
                            client.getInputStream().bufferedReader().forEachLine { say(answer(it)) }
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

    override fun close() {
        isClosed.set(true)
        imap.close()
        smtp.close()
    }

    private companion object {
        const val ALIAS = "test-mail-server"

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

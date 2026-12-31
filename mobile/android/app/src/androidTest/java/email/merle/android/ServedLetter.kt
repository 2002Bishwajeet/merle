package email.merle.android

import java.util.Base64

/** A message on the [FakeMailServer]: its BODYSTRUCTURE, the [size] it claims to have, and what each section holds. */
class ServedLetter(val structure: String, val size: Int, val sections: Map<String, String>) {
    companion object {
        /** One small enough to come whole. */
        fun whole(source: String) = ServedLetter("""("TEXT" "PLAIN" NIL NIL NIL "7BIT" ${source.length} 1)""", source.length, mapOf("" to source))

        /** One so large that its file stays on the server, as it says. */
        fun withFile(name: String, content: ByteArray): ServedLetter {
            val file = Base64.getMimeEncoder().encodeToString(content)
            val structure = """(("TEXT" "PLAIN" NIL NIL NIL "7BIT" 10 1)("APPLICATION" "PDF" ("NAME" "$name") NIL NIL "BASE64" ${file.length} NIL ("ATTACHMENT" ("FILENAME" "$name")) NIL) "MIXED")"""
            val sections = mapOf(
                "HEADER" to "From: Ada Lovelace <ada@example.org>\r\nTo: bea@example.org\r\nSubject: A file\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=part\r\n\r\n",
                "1.MIME" to "Content-Type: text/plain\r\n\r\n",
                "1" to "It's here.",
                "2.MIME" to "Content-Type: application/pdf; name=\"$name\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"$name\"; size=${content.size}\r\n\r\n",
                "2" to file,
            )
            return ServedLetter(structure, 3 * 1024 * 1024, sections)
        }
    }
}

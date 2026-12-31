# Translating Merle

Merle speaks English, German, French, Spanish, Portuguese (Brazil), Hindi and Danish. You don't need to know Rust, or to build Merle, to correct a language or to add one: its texts are one file, and GitHub lets you edit that file in the browser.

A language nobody who speaks it has read says "Beta" beside its name in Settings › Appearance. All but English are in beta: if you speak one of them, please read it through.

## Correct a text

1. Open the file of the language in [`crates/app/locales`](../crates/app/locales):

   | Language | File |
   |---|---|
   | German | [`de.json`](../crates/app/locales/de.json) |
   | French | [`fr.json`](../crates/app/locales/fr.json) |
   | Spanish | [`es.json`](../crates/app/locales/es.json) |
   | Portuguese (Brazil) | [`pt-BR.json`](../crates/app/locales/pt-BR.json) |
   | Hindi | [`hi.json`](../crates/app/locales/hi.json) |
   | Danish | [`da.json`](../crates/app/locales/da.json) |

2. Search the page for the words you saw in Merle. Each line is a key and its text:

   ```json
   "action.snooze": "Zurückstellen",
   ```

3. Press the pencil ("Edit this file") and change the text on the right. Leave the key on the left as it is. GitHub makes you a copy of the project to edit, if you have none.
4. Press `Commit changes…`, then open a pull request. Say what was wrong. If you changed a [warning](#warnings), add what your text says in English.

No GitHub account, or no time for a pull request? [Open an issue](https://github.com/2002Bishwajeet/merle/issues/new) with the language, the text as it is and as it should be.

To see what a text is for, look up its key in [`en.json`](../crates/app/locales/en.json), then in [`notes.json`](../crates/app/locales/notes.json), which explains the short ones: whether "Archive" is a folder or a button, or what a `%{when}` stands for.

## Rules for a text

- **Placeholders stay.** Merle fills in `%{count}`, `%{address}` and the like. Keep each one the English text has, spelled the same; put it where your language wants it.
- **`**bold**` stays** around the words that mean the same.
- **Counts have forms.** A key that ends in `.one`, `.other` or another form is one text for each way your language counts. `.one` can cover more than 1: in French, Portuguese and Hindi it is also used for 0. French, Spanish and Portuguese also have `.many`, for whole millions ("1 million de messages"); Merle writes such numbers in digits, so there it says the same as `.other`.
- **Use your language's quotation marks**, never the straight `"`, which ends the text in the file. A backslash isn't allowed either.
- **Keep it about as long as the English**, above all on buttons. Merle's windows go down to 900 pixels wide.
- **Say it as your system's mail app would**, in plain words, and use the words in the list below. German says du, French vous, Spanish tú, Portuguese você, Hindi आप, Danish du.
- **Names stay**: Merle, Homebase, OpenPGP, S/MIME, IMAP, SMTP, Gravatar, and what other programs call their own buttons.
- **Keys stay in order**, one text a line, as in `en.json`.

### Warnings

Some texts decide what people trust: whether a message is encrypted, who signed it, what happens to a key, what an agent may do. Any text about encryption, signatures, keys, certificates, passwords, agents, remote images or deleting is one, whatever its key is. Most of their keys begin with `trust.`, `approve.`, `agents.`, `keys.`, `keyring.`, `pgp.`, `smime.`, `seal.`, `encryption.`, `unprotected.`, `compose.key.`, `contacts.`, `homebase.`, `login.`, `setup.`, `trouble.untrusted`, `remote.` or `delete.`. Translate everything they say. "Could not be verified" is not "is false", "wasn't encrypted" is not "can't be encrypted", and a warning that something can't be undone has to say so. A pull request that changes one gives its translation back into English.

## The words

One word for one thing, everywhere. They are the ones Apple Mail uses in each language, where it has one.

| English | German | French | Spanish | Portuguese (Brazil) | Hindi | Danish |
|---|---|---|---|---|---|---|
| Inbox | Posteingang | Boîte de réception | Bandeja de entrada | Caixa de entrada | इनबॉक्स | Indbakke |
| Archive (the folder) | Archiv | Archives | Archivo | Arquivo | आर्काइव | Arkiv |
| Archive (to do it) | Archivieren | Archiver | Archivar | Arquivar | आर्काइव करें | Arkiver |
| Drafts | Entwürfe | Brouillons | Borradores | Rascunhos | ड्राफ़्ट | Udkast |
| Sent | Gesendet | Envoyés | Enviados | Enviados | भेजे गए | Sendt |
| Junk | Spam | Indésirables | No deseado | Indesejados | जंक | Reklamepost |
| Trash | Papierkorb | Corbeille | Papelera | Lixo | ट्रैश | Papirkurv |
| Delete | Löschen | Supprimer | Eliminar | Apagar | डिलीट करें | Slet |
| Snooze | Zurückstellen | Reporter | Posponer | Adiar | स्नूज़ करें | Udsæt |
| Flag | Markieren | Mettre un drapeau | Poner indicador | Sinalizar | फ़्लैग करें | Sæt flag |
| Reply | Antworten | Répondre | Responder | Responder | जवाब दें | Svar |
| Forward | Weiterleiten | Transférer | Reenviar | Encaminhar | फ़ॉरवर्ड करें | Videresend |
| Attachment | Anhang | Pièce jointe | Adjunto | Anexo | अटैचमेंट | Bilag |
| Signature | Signatur | Signature | Firma | Assinatura | सिग्नेचर | Signatur |
| Key | Schlüssel | Clé | Clave | Chave | कुंजी | Nøgle |
| Passphrase | Passphrase | Phrase secrète | Frase de contraseña | Frase secreta | पासफ़्रेज़ | Adgangsudtryk |
| Fingerprint | Fingerabdruck | Empreinte | Huella digital | Impressão digital | फ़िंगरप्रिंट | Fingeraftryk |
| Revoked | Widerrufen | Révoquée | Revocada | Revogada | रद्द की गई | Tilbagekaldt |
| Encrypted | Verschlüsselt | Chiffré | Cifrado | Criptografada | एन्क्रिप्टेड | Krypteret |
| Signed by | Signiert von | Signé par | Firmado por | Assinada por | ने हस्ताक्षर किए | Signeret af |
| Agent | Agent | Agent | Agente | Agente | एजेंट | Agent |
| Settings | Einstellungen | Paramètres | Ajustes | Ajustes | सेटिंग्ज़ | Indstillinger |

Hindi has two words for a signature: सिग्नेचर is the lines under your mail, हस्ताक्षर the proof of who sent it.

To change a word, change it here and in every text of the language that uses it.

## Add a language

1. In [`crates/app/locales`](../crates/app/locales), press `Add file`, `Create new file`, and name it by the [tag of the language](https://www.w3.org/International/questions/qa-choosing-language-tags): `it.json`, `pt-PT.json`.
2. Paste the whole of `en.json` into it, and translate what stands on the right of each line.
3. Find your language in the [table of plural forms](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html), under "cardinal". Give each count all the forms it lists. Polish, for example, has `one`, `few`, `many` and `other`, so `drafts.one` and `drafts.other` become four lines. Japanese has only `other`, so its `.one` lines go.
4. Add a column to [the words](#the-words) above.
5. Open a pull request. Say that you speak the language, or that you don't, and give the warnings' translations back into English. Whoever reviews it can add the rest, if you'd rather not:
   - in [`crates/app/src/texts.rs`](../crates/app/src/texts.rs), an entry in `LANGUAGES` like the others, with the tag, the language's own name for itself, and `beta: true`;
   - in [`scripts/harness/texts.py`](../scripts/harness/texts.py), a line in `COUNTS` with the plural forms.

The names of days and months, the order of a date and the marks in numbers are texts too: `date.` and `number.`.

Merle can't show Arabic, Hebrew, Persian or Urdu well yet: its window doesn't mirror. They wait for [#143](https://github.com/2002Bishwajeet/merle/issues/143).

## Take a language out of beta

Someone who speaks the language uses Merle in it, reads the file through against `en.json`, and corrects what is wrong in a pull request that sets the language's `beta` to `false` in `texts.rs` and says so.

## What the checks say

Every pull request is checked, and a mistake in a language fails it with the file, the key and what is wrong:

| It says | What to do |
|---|---|
| `this isn't JSON` | On that line a comma or a quotation mark is missing, or there is one too many. The last text has no comma. |
| `sort it by key, one text a line` | Put the line where it stands in `en.json`, with two spaces before it. |
| `no text for …` | A text is missing. English got a new one, or a plural form isn't there. |
| `English has no text …` | The key is misspelled, or English no longer has it. |
| `… is empty` | Write the text. |
| `… has the placeholders …` | Give it the ones the English text has. |
| `a text has an escape` | Take out the backslash. Use your language's quotation marks. |

If you have the project on your computer, `python3 scripts/harness/texts.py` runs the same check in a second.

A new English text needs one in every language, in the same pull request. An agent or a person who doesn't speak the language may write it: that is what the beta mark is for. In a language out of beta, say in the pull request which texts need a reader.

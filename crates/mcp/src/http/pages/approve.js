import { ask, at, passkeyFor, run, show } from "./page.js";

const main = document.querySelector("main");
let token;
let mail;

const post = (path, body = {}) => ask(path, body, { "x-merle-token": token });
const time = (seconds) => new Date(seconds * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });

const size = (bytes) =>
  bytes < 1000 ? `${bytes} bytes` : bytes < 1e6 ? `${Math.round(bytes / 1000)} KB` : `${(bytes / 1e6).toFixed(1)} MB`;

const element = (kind, content) => {
  const made = document.createElement(kind);
  made.append(content);
  return made;
};

const facts = (mail) => [
  ["From", [mail.from]],
  ["Reply to", mail.reply_to ? [mail.reply_to] : []],
  ["To", mail.to],
  ["Cc", mail.cc],
  ["Bcc", mail.bcc],
  // What a reader that doesn't load the pictures shows in their place.
  ["Image text", mail.image_texts],
  ["OpenPGP", [[mail.sign && "signed", mail.encrypt && "encrypted"].filter(Boolean).join(" and ")].filter(Boolean)],
];

function read(shown) {
  mail = shown;
  at("subject").textContent = mail.subject || "(no subject)";
  at("agent").textContent = mail.agent;
  at("account").textContent = mail.account;
  at("facts").replaceChildren(
    ...facts(mail)
      .filter(([, values]) => values.length)
      .flatMap(([name, values]) => [
        element("dt", name),
        // Each on its own, so that no name can look like the next address.
        ...values.map((value) => element("dd", element("bdi", value))),
      ]),
  );
  at("text").textContent = mail.text;
  at("as-text").open = !mail.has_html || mail.quotes;
  at("as-sent").hidden = !mail.has_html;
  at("as-sent").src = mail.has_html ? `/approve/mail?send=${mail.id}` : "about:blank";
  at("with-quote").hidden = !mail.quotes;
  at("quote").src = mail.quotes ? `/approve/quote?send=${mail.id}` : "about:blank";
  at("remote").hidden = !mail.remote;
  at("remote").textContent = `It also loads things from the web, which this page leaves out: ${mail.remote}.`;
  at("with-files").hidden = mail.files.length === 0;
  at("files").replaceChildren(
    ...mail.files.map((file, index) => {
      const link = element("a", element("bdi", file.name || "(no name)"));
      link.href = `/approve/file?send=${mail.id}&file=${index}`;
      link.download = file.name;
      const item = element("li", link);
      item.append(element("span", `${file.type}, ${size(file.size)}`));
      return item;
    }),
  );
  at("origin").textContent =
    `Asked ${time(mail.asked_at)} from ${mail.source}${mail.client ? ` through ${mail.client}` : ""}. ` +
    `It counts as rejected after ${time(mail.expires_at)}.`;
  at("changed").hidden = !mail.changed;
  at("approve").hidden = mail.changed;
  main.classList.add("wide");
  show("mail");
  scrollTo(0, 0);
}

function done(outcome, waiting) {
  mail = undefined;
  at("as-sent").src = at("quote").src = "about:blank";
  main.classList.remove("wide");
  at("outcome").textContent = outcome;
  at("left").textContent =
    waiting === 0 ? "No other email waits for you." : waiting === 1 ? "One more waits for you." : `${waiting} more wait for you.`;
  at("next").hidden = waiting === 0;
  show("done");
}

async function next(send) {
  const { send: shown, answered, waiting } = await post("/approve/waiting", { send });
  if (send && shown?.id !== send) {
    done(answered ? `This email was ${answered} already` : "This email doesn't wait for you", waiting.length);
  } else if (shown) {
    read(shown);
  } else {
    done("Nothing waits for you", 0);
  }
}

at("use-passkey").addEventListener("click", () =>
  run(async () => {
    ({ token } = await ask("/approve/sign-in", { passkey: await passkeyFor(main.dataset) }));
    const asked = Number(new URLSearchParams(location.search).get("send"));
    await next(Number.isSafeInteger(asked) && asked > 0 ? asked : undefined);
  }),
);

at("approve").addEventListener("click", () =>
  run(async () => {
    const { id: send, digest } = mail;
    const passkey = await passkeyFor(await post("/approve/challenge", { send, digest }));
    const { waiting } = await post("/approve/decide", { send, approve: true, passkey });
    done("Approved, and on its way", waiting.length);
  }),
);

at("reject").addEventListener("click", () =>
  run(async () => {
    const { waiting } = await post("/approve/decide", { send: mail.id, approve: false });
    done("Rejected. It won't be sent", waiting.length);
  }),
);

at("next").addEventListener("click", () => run(() => next()));

at("sign-out").addEventListener("click", () =>
  run(async () => {
    await post("/approve/sign-out");
    location.replace("/approve");
  }),
);

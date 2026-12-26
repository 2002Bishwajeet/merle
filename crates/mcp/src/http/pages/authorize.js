import { Problem, ask, at, bytes, run, show, text } from "./page.js";

const { challenge, party } = document.querySelector("main").dataset;
let ticket;

const chosen = (name) => [...document.querySelectorAll(`input[name=${name}]:checked`)].map((box) => box.value);

at("use-passkey").addEventListener("click", () =>
  run(async () => {
    if (!window.PublicKeyCredential) throw new Problem("This browser has no passkeys. Open the page in another one.");
    const passkey = await navigator.credentials.get({
      publicKey: { challenge: bytes(challenge), rpId: party, userVerification: "required" },
    });
    const asked = await ask("/authorize/sign-in", {
      request: location.search.slice(1),
      passkey: {
        id: passkey.id,
        client: text(passkey.response.clientDataJSON),
        authenticator: text(passkey.response.authenticatorData),
        signature: text(passkey.response.signature),
      },
    });
    ticket = asked.ticket;
    showConsent(asked);
  }),
);

function showConsent(asked) {
  for (const name of document.querySelectorAll(".client")) name.textContent = asked.client;
  at("client-host").textContent = asked.client_host;
  at("redirect-host").textContent = asked.redirect_host;
  at("is-local").hidden = !asked.is_local;
  at("label").value = asked.client;
  for (const box of document.querySelectorAll("input[name=scope]")) {
    box.checked = asked.scopes.includes(box.value);
    box.parentElement.hidden = !box.checked;
  }
  for (const { id, address } of asked.accounts) {
    const box = Object.assign(document.createElement("input"), { type: "checkbox", name: "account", value: id });
    box.checked = asked.accounts.length === 1;
    const choice = Object.assign(document.createElement("label"), { className: "choice" });
    choice.append(box, address);
    at("accounts").append(choice);
  }
  const none = asked.accounts.length === 0;
  at("no-account").hidden = !none;
  for (const id of ["accounts", "scopes", "allow", "ends"]) at(id).hidden = none;
  at("label").parentElement.hidden = none;
  show("consent");
}

async function decide(decision) {
  const { location: next } = await ask("/authorize/decide", { ticket, ...decision });
  show("back");
  location.replace(next);
}

at("decision").addEventListener("submit", (event) => {
  event.preventDefault();
  run(async () => {
    const decision = {
      allow: true,
      label: at("label").value,
      scopes: chosen("scope"),
      accounts: chosen("account").map(Number),
    };
    if (decision.accounts.length === 0) throw new Problem("Choose at least one account.");
    if (decision.scopes.length === 0) throw new Problem("Choose at least one thing it may do.");
    await decide(decision);
  });
});

at("refuse").addEventListener("click", () => run(() => decide({ allow: false })));

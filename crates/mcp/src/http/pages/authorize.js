import { Problem, ask, at, passkeyFor, run, show } from "./page.js";

let ticket;

const chosen = (name) => [...document.querySelectorAll(`input[name=${name}]:checked`)].map((box) => box.value);

at("use-passkey").addEventListener("click", () =>
  run(async () => {
    const passkey = await passkeyFor(document.querySelector("main").dataset);
    const asked = await ask("/authorize/sign-in", { request: location.search.slice(1), passkey });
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
    box.parentElement.hidden = !asked.scopes.includes(box.value);
    box.checked = !box.parentElement.hidden && box.value !== "send";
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

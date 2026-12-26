export const at = (id) => document.getElementById(id);

export const bytes = (text) =>
  Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

export const text = (buffer) =>
  btoa(String.fromCharCode(...new Uint8Array(buffer)))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");

/** Something to tell the reader, in words of its own. */
export class Problem extends Error {}

/** What the owner's passkey signs for `challenge`, as the server reads it. */
export async function passkeyFor({ challenge, party }) {
  if (!window.PublicKeyCredential) throw new Problem("This browser has no passkeys. Open the page in another one.");
  const { id, response } = await navigator.credentials.get({
    publicKey: { challenge: bytes(challenge), rpId: party, userVerification: "required" },
  });
  return {
    id,
    client: text(response.clientDataJSON),
    authenticator: text(response.authenticatorData),
    signature: text(response.signature),
  };
}

export async function ask(path, body, headers = {}) {
  const answer = await fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
  if (answer.status === 429) {
    const minutes = Math.ceil(Number(answer.headers.get("retry-after")) / 60);
    throw new Problem(`Too many tries from this address. Try again in ${minutes} min.`);
  }
  const said = await answer.json().catch(() => ({}));
  if (!answer.ok) throw new Problem(said.problem ?? "Merle can't answer now. Try again in a moment.");
  return said;
}

/** Runs `step` while its buttons wait, and says what went wrong. */
export async function run(step) {
  const buttons = document.querySelectorAll("button");
  const problem = at("problem");
  problem.textContent = "";
  buttons.forEach((button) => (button.disabled = true));
  try {
    await step();
  } catch (error) {
    problem.textContent =
      error instanceof Problem
        ? error.message
        : error.name === "NotAllowedError"
          ? "No passkey was used. Try again when you are ready."
          : "That didn't work. Check your connection and try again.";
  } finally {
    buttons.forEach((button) => (button.disabled = false));
  }
}

/** Shows `id` in place of the step before, and moves a screen reader there. */
export function show(id) {
  for (const step of document.querySelectorAll("main > section")) step.hidden = step.id !== id;
  at(id).querySelector("h1").focus();
}

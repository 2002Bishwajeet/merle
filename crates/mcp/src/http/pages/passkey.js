import { Problem, ask, at, bytes, run, show, text } from "./page.js";

const ES256 = -7;
const code = location.hash.slice(1);
// The code opens the server to whoever has it, so it doesn't stay in the address or the history.
history.replaceState(null, "", location.pathname);

at("add-passkey").addEventListener("click", () =>
  run(async () => {
    if (!code) throw new Problem("Open the whole link that merle-ctl passkey add printed.");
    if (!window.PublicKeyCredential) throw new Problem("This browser has no passkeys. Open the link in another one.");
    const { challenge, party } = await ask("/passkey/start", { code });
    const passkey = await navigator.credentials.create({
      publicKey: {
        challenge: bytes(challenge),
        rp: { id: party, name: "Merle" },
        user: { id: new TextEncoder().encode("owner"), name: "owner", displayName: "Owner" },
        pubKeyCredParams: [{ type: "public-key", alg: ES256 }],
        authenticatorSelection: { residentKey: "required", requireResidentKey: true, userVerification: "required" },
        attestation: "none",
      },
    });
    await ask("/passkey/finish", {
      code,
      passkey: {
        id: passkey.id,
        client: text(passkey.response.clientDataJSON),
        authenticator: text(passkey.response.getAuthenticatorData()),
      },
    });
    show("added");
  }),
);

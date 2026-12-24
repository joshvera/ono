// A browser with a passkey for localhost, in software. It signs what a test tells it to, also what no browser would.
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";

const sha256 = data => createHash("sha256").update(data).digest();
export const PRESENT = 0x01;
export const VERIFIED = 0x04;

export class Authenticator {
  #privateKey;

  constructor(origin, { alg = "ES256", account = "vera", name = "laptop" } = {}) {
    const { privateKey, publicKey } = alg === "ES256"
      ? generateKeyPairSync("ec", { namedCurve: "P-256" }) : generateKeyPairSync("rsa", { modulusLength: 2048 });
    this.#privateKey = privateKey;
    /** The entry for ONO_PASSKEYS. */
    this.entry = {
      account, name, origin, id: randomBytes(32).toString("base64url"), alg,
      publicKey: publicKey.export({ format: "der", type: "spki" }).toString("base64url"),
    };
  }

  /** The JSON of an assertion. `challenge` is base64url, as the worker gives it. */
  assert(challenge, { client = {}, rpId = "localhost", flags = PRESENT | VERIFIED } = {}) {
    const clientData = Buffer.from(JSON.stringify({
      type: "webauthn.get", challenge, origin: this.entry.origin, crossOrigin: false, ...client,
    }));
    const data = Buffer.concat([sha256(rpId), Buffer.from([flags, 0, 0, 0, 0])]);
    return this.wrap(clientData, data, sign("sha256", Buffer.concat([data, sha256(clientData)]), this.#privateKey));
  }

  wrap(clientData, authenticatorData, signature) {
    const { id } = this.entry;
    return { id, rawId: id, type: "public-key", clientExtensionResults: {}, response: {
      clientDataJSON: clientData.toString("base64url"), authenticatorData: authenticatorData.toString("base64url"),
      signature: signature.toString("base64url"),
    } };
  }
}

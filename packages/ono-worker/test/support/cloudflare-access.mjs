// A Cloudflare Access team that signs like the real one, with its own keys.
import { generateKeyPairSync, sign } from "node:crypto";

export const TEAM = "team.cloudflareaccess.com";
export const AUD = "a1".repeat(32);
export const EMAIL = "vera@example.com";
export const CF_ACCESS = JSON.stringify({
  teamDomain: TEAM, aud: AUD, accounts: { "Vera@Example.com": "vera", "other@example.com": "other" },
});

const encode = value => Buffer.from(JSON.stringify(value)).toString("base64url");

/** What Access says about someone who signed in just now. */
export const claims = (more = {}, now = Date.now()) => {
  const seconds = Math.floor(now / 1_000);
  return {
    aud: [AUD], email: EMAIL, iss: `https://${TEAM}`, iat: seconds, nbf: seconds, exp: seconds + 3_600,
    type: "app", identity_nonce: "nonce", sub: "7335d417-61da-459d-899c-0a01c76a2f94", country: "US", ...more,
  };
};

export class Signer {
  #privateKey;

  constructor(kid) {
    const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
    this.#privateKey = privateKey;
    this.kid = kid;
    this.jwk = { ...publicKey.export({ format: "jwk" }), kid, alg: "RS256", use: "sig" };
  }

  /** A JWT with these claims, and with anything in its header. */
  sign(payload = claims(), header = {}) {
    const signed = `${encode({ alg: "RS256", kid: this.kid, typ: "JWT", ...header })}.${encode(payload)}`;
    return `${signed}.${sign("RSA-SHA256", Buffer.from(signed), this.#privateKey).toString("base64url")}`;
  }
}

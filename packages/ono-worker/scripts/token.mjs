// Makes a token and its entry for the ONO_ACCESS secret. The token is shown once and stored nowhere.
import { createHash, randomBytes } from "node:crypto";

const [account, role, host] = process.argv.slice(2);
if (!account || !["mcp", "viewer", "host"].includes(role) || (role === "host") !== Boolean(host)) {
  console.error("usage: token <account> mcp|viewer\n       token <account> host <host>");
  process.exit(2);
}
const token = `ono_${randomBytes(32).toString("base64url")}`;
const sha256 = createHash("sha256").update(token).digest("hex");
console.error("Give this to the client:");
console.log(token);
console.error("Add this to the list in ONO_ACCESS:");
console.error(JSON.stringify({ account, role, ...(host ? { host } : {}), sha256 }));

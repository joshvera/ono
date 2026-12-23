// The real ono-worker in `workerd`, on this machine only. Given a directory for its
// storage and the ONO_ACCESS list, prints its port and runs until stdin closes.
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const [directory, access] = process.argv.slice(2);
const worker = new URL("../../../../packages/ono-worker/", import.meta.url);
const require = createRequire(new URL("package.json", worker));
const { build } = require("esbuild");
const { Miniflare } = require("miniflare");

const { outputFiles: [bundle] } = await build({
  entryPoints: [fileURLToPath(new URL("src/index.ts", worker))],
  bundle: true, format: "esm", target: "es2023", write: false, external: ["cloudflare:workers"],
});
const flare = new Miniflare({
  host: "127.0.0.1",
  port: 0,
  // Or it would download an example of `request.cf`.
  cf: false,
  resourcePersistencePath: directory,
  workers: [{ config: {
    name: "ono", compatibilityDate: "2026-12-01",
    manifest: { mainModule: "index.js", modulesRoot: "/", modules: { "index.js": { type: "esm", contents: bundle.text } } },
    env: {
      ACCOUNTS: { type: "durable-object", worker: "ono", exportName: "Account" },
      ONO_ACCESS: { type: "text", value: access },
    },
    exports: { Account: { type: "durable-object", storage: "sqlite" } },
  } }],
});
process.stdin.resume().on("end", async () => {
  await flare.dispose();
  process.exit(0);
});
console.log((await flare.ready).port);

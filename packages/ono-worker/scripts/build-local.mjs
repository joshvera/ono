// Makes one directory with everything that the local worker needs: workerd itself, its config, the Worker and ono-web.
import { chmod, copyFile, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { constants } from "node:fs";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build as bundle } from "esbuild";
// The binary of this platform. node_modules/.bin/workerd is a script that needs Node and node_modules.
import workerd from "workerd";
import { build as buildWeb } from "../../ono-web/build.mjs";

const here = fileURLToPath(new URL("..", import.meta.url));
const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8" };

/** ono-web's files by path, as local.ts serves them. */
async function web() {
  const directory = await mkdtemp(join(tmpdir(), "ono-web-"));
  try {
    await buildWeb(directory, { isLocal: true });
    const files = {};
    for (const entry of await readdir(directory, { recursive: true, withFileTypes: true })) {
      // _headers is for Cloudflare. local.ts sets its own.
      if (!entry.isFile() || entry.name === "_headers") continue;
      const path = join(entry.parentPath, entry.name);
      const type = TYPES[extname(path)];
      if (!type) throw new Error(`no content type for ${path}`);
      files[path.slice(directory.length).replaceAll("\\", "/")] = { type, body: await readFile(path, "utf8") };
    }
    return files;
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

/** Writes its own files into outdir and leaves any others alone. */
export async function buildLocal(outdir) {
  await mkdir(outdir, { recursive: true });
  await bundle({
    entryPoints: [join(here, "src/local.ts")], outfile: join(outdir, "worker.js"),
    bundle: true, format: "esm", target: "es2023", external: ["cloudflare:workers"], legalComments: "none", logLevel: "warning",
  });
  await writeFile(join(outdir, "web.json"), JSON.stringify(await web()));
  await copyFile(join(here, "config.capnp"), join(outdir, "config.capnp"));
  // A clone where the file system has them, since it is over 100 MB.
  // Removed first, because macOS kills a program whose file is changed under it.
  const program = join(outdir, "workerd");
  await rm(program, { force: true });
  await copyFile(workerd.default, program, constants.COPYFILE_FICLONE);
  await chmod(program, 0o755);
  // An upgrade has to copy the data before another workerd opens it.
  await writeFile(join(outdir, "version.json"), `${JSON.stringify({ workerd: workerd.version })}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const outdir = resolve(process.argv[2] ?? join(here, "dist/local"));
  await buildLocal(outdir);
  console.log(outdir);
}

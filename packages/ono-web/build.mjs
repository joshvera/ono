// Bundles ono-web into static files. `--serve` rebuilds on every change and serves them on this machine.
import { copyFile, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as esbuild from "esbuild";

const here = fileURLToPath(new URL(".", import.meta.url));

const page = outdir => ({
  name: "page",
  setup(build) {
    build.onEnd(async ({ errors, metafile }) => {
      if (errors.length > 0) return;
      const built = extension => {
        const path = Object.keys(metafile.outputs).find(output => output.endsWith(extension));
        if (!path) throw new Error(`the build made no ${extension} file`);
        return `/assets/${basename(path)}`;
      };
      const html = await readFile(join(here, "src/index.html"), "utf8");
      await writeFile(join(outdir, "index.html"), html.replace("%STYLE%", built(".css")).replace("%SCRIPT%", built(".js")));
    });
  },
});

const options = (outdir, { isDev = false, isLocal = false } = {}) => ({
  absWorkingDir: here,
  entryPoints: { app: isLocal ? "src/ui/main-local.tsx" : "src/ui/main.tsx", style: "src/style.css" },
  outdir: join(outdir, "assets"), entryNames: isDev ? "[name]" : "[name]-[hash]",
  bundle: true, format: "esm", target: ["es2023", "safari17.4"], jsx: "automatic", metafile: true,
  minify: !isDev, sourcemap: isDev ? "inline" : false, legalComments: "none",
  define: { "process.env.NODE_ENV": isDev ? '"development"' : '"production"' },
  plugins: [page(outdir)],
});

/** Replaces outdir. Returns the size of every file in bytes. `isLocal` is for ono-worker's build:local: people sign in with a passkey. */
export async function build(outdir, { isLocal = false } = {}) {
  await rm(outdir, { recursive: true, force: true });
  await mkdir(outdir, { recursive: true });
  const { metafile } = await esbuild.build(options(outdir, { isLocal }));
  await copyFile(join(here, "public/_headers"), join(outdir, "_headers"));
  return Object.entries(metafile.outputs).map(([path, { bytes }]) => ({ file: basename(path), bytes }));
}

async function serve(outdir) {
  await mkdir(outdir, { recursive: true });
  const context = await esbuild.context(options(outdir, { isDev: true }));
  await context.watch();
  // Every path without a file is a route of the app.
  const { port } = await context.serve({ host: "localhost", servedir: outdir, fallback: join(outdir, "index.html") });
  console.log(`http://localhost:${port}  (set the worker's WEB_ORIGIN to exactly this)`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const outdir = join(here, "dist");
  if (process.argv.includes("--serve")) await serve(outdir);
  else for (const { file, bytes } of await build(outdir)) console.log(`${file}  ${(bytes / 1024).toFixed(1)} kB`);
}

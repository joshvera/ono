// Compiles a copy of host-watch with one expression changed, and drives it. A test of specs/host-watch.spock starts it
// with the name of the change, and expects the copy to diverge from the model.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import process from "node:process";

// [module, expression that occurs once, replacement]
const rules = {
  sends_before_it_saves: ["teller", "let _ = store.save(&copy);", ""],
  tells_before_it_looks: ["book", "if !self.is_known {", "if false {"],
  takes_the_state_file_for_a_look: ["book", "#[serde(skip)]\n    is_known", "is_known"],
  a_crash_forgets_what_was_told: ["teller", "saved: Some(book.clone()),\n                },\n                book,", "saved: Some(book),\n                },\n                Book::default(),"],
  a_lost_answer_is_taken_for_a_yes: ["teller", "if is_taken {", "if is_taken || !is_taken {"],
  forgets_what_was_not_told: ["book", "self.past.push(past);", "if self.told == Some(since) {\n                    self.past.push(past);\n                }"],
  settles_what_is_open_now: ["book", "self.told = Some(since);", "self.told = self.open;"],
  forgets_an_end_during_the_prompt: ["book", "past.since >= since", "past.since > since"],
  an_end_settles_later_incidents: ["book", "self.past.retain(|past| past.since > last.since)", "self.past.retain(|past| past.since < last.since)"],
  tells_again_while_it_lasts: ["book", "(Some(since), _) if self.told == Some(since) => return None,", ""],
  tells_how_it_was: ["book", "(Some(since), _) => (Change::Began(since), &self.past[..]),", "(Some(since), None) => (Change::Began(since), &self.past[..]),\n            (Some(_), Some(past)) => (Change::Ended(*past), &self.past[..self.past.len() - 1]),"],
  prompts_are_not_counted: ["book", "self.sent.push(Sent { id, at: now });", "let _ = Sent { id, at: now };"],
  a_second_try_is_a_second_prompt: ["book", "self.sent.iter().any(|sent| sent.id == id) || self.sent.len() < per_hour", "self.sent.len() < per_hour"],
  the_hour_never_ends: ["book", "now.abs_diff(sent.at) < HOUR", "now.abs_diff(sent.at) < HOUR * 1_000"],
};

process.chdir(resolve(import.meta.dirname, "../../.."));
const [fault, ...args] = process.argv.slice(2);
if (!Object.hasOwn(rules, fault)) throw new Error("no rule is called " + fault);
const [changed, before, after] = rules[fault];
const root = resolve("target/host-watch-drive", fault);
const crate = "tools/host-watch";
const shared = "crates/processes";
const read = path => readFileSync(path, "utf8");
function put(path, data) {
  const to = resolve(root, path);
  mkdirSync(dirname(to), { recursive: true });
  // Cargo looks at the time of a file, so one that is the same stays as it is.
  if (!existsSync(to) || read(to) !== data) writeFileSync(to, data);
}
// A name of its own, so that no copy runs what was compiled for another.
const name = "host-watch-" + fault.replaceAll("_", "-");
put("Cargo.toml", read("Cargo.toml").replace(/^members = .*$/m, `members = ["${crate}", "${shared}"]`));
put("Cargo.lock", read("Cargo.lock"));
put(crate + "/Cargo.toml", read(crate + "/Cargo.toml").replace('name = "host-watch"', `name = "${name}"`) + '\n[lib]\nname = "host_watch"\n');
for (const file of readdirSync(crate + "/src")) {
  let source = read(`${crate}/src/${file}`);
  if (file === changed + ".rs") {
    if (source.split(before).length !== 2) throw new Error("stale mutation: " + fault);
    source = source.replace(before, () => after);
  }
  put(`${crate}/src/${file}`, source);
}
put(shared + "/Cargo.toml", read(shared + "/Cargo.toml"));
for (const file of readdirSync(shared + "/src")) put(`${shared}/src/${file}`, read(`${shared}/src/${file}`));
put(`${crate}/examples/${fault}.rs`, read(crate + "/examples/drive.rs"));
const { status } = spawnSync(
  "cargo",
  ["run", "-q", "--offline", "--manifest-path", root + "/Cargo.toml", "--target-dir", resolve("target/host-watch-drive/build"), "-p", name, "--example", fault, "--", ...args],
  { stdio: "inherit", env: { ...process.env, RUSTFLAGS: "-Awarnings" } },
);
process.exitCode = status ?? 1;

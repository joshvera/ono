// Spock's driver for specs/heavy-switch.spock. The scripts are those in tools/heavy/switch, run by real shells, and the person types
// the commands of the README. Both queues are played by small programs that only say that they run.
//
// Every process stops at each point that the model names, until the driver lets it go on. Most of these points are programs that the
// scripts call anyway (sleep, id). Only just before an exec is a line put into the copy of drain.sh that runs here.
// The argument is the name of a rule that is broken in that copy, or in the commands.
import { spawn, spawnSync } from "node:child_process";
import { accessSync, appendFileSync, chmodSync, constants, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import process from "node:process";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";

// [file, text that occurs once, replacement]
const rules = {
  lets_inner_calls_wait: ["drain.sh", 'if [ -n "$drain_marked" ] || ', "if "],
  ignores_that_it_is_closed: ["drain.sh", "drain_older=closed-heavy.sh drain_marked=\n", "drain_older=closed-heavy.sh\n"],
  ignores_that_it_is_open_again: ["drain.sh", "${HEAVY_JOB:+marked}$drain_now", "$drain_now"],
  takes_what_it_sees_first: ["drain.sh", '"$drain_seen") ', "*) "],
  takes_another_drain_for_the_switch: ["drain.sh", '    *": heavy-waits-for-the-switch"*) ;;\n', ""],
  takes_what_nobody_may_run: ["drain.sh", ' || [ ! -x "$drain_at" ]', ""],
  waits_for_a_script_for_ever: ["drain.sh", '[ "$drain_left" -gt 0 ] && continue', "continue"],
  ignores_quit: ["drain.sh", 'trap "exit 131" QUIT\n', ""],
  copies_the_older_script: ["README.md", "ln heavy.sh older-heavy.sh", "cp heavy.sh older-heavy.sh"],
  only_looks: ["README.md", 'install -m 755 "$SWITCH/drain.sh" new && mv new older-heavy.sh', "true"],
  looks_only_for_programs: ["README.md", "lsof closed-heavy.sh", "true"],
  looks_only_for_shells: ["README.md", "pgrep -fl heavy.py", "true"],
  goes_back_with_the_script_of_the_first: ["README.md", "ln heavy.sh new && mv new older-heavy.sh", "cp before-heavy.sh new && mv new older-heavy.sh"],
};

const here = resolve(import.meta.dirname, "..");
const fault = process.argv[2];
if (fault !== undefined && !Object.hasOwn(rules, fault)) throw new Error("no rule is called " + fault);
function replaceOnce(source, before, after) {
  if (source.split(before).length !== 2) throw new Error("not there, or not once: " + before);
  return source.replace(before, () => after);
}
function broken(file, source) {
  const [changed, before, after] = rules[fault] ?? [];
  return changed === file ? replaceOnce(source, before, after) : source;
}

const MARK = ": heavy-waits-for-the-switch";
let drain = broken("drain.sh", readFileSync(join(here, "switch/drain.sh"), "utf8"));
drain = replaceOnce(drain, 'exec "$drain_folder/$drain_older"', 'drive-gate passed; exec "$drain_folder/$drain_older"');
drain = replaceOnce(drain, 'exec "$drain_at"', 'drive-gate "goes-to-${drain_at##*/}"; exec "$drain_at"');
const second = readFileSync(join(here, "switch/heavy.sh"), "utf8");
const first = `#!/bin/sh
[ "\${1-}" = --status ] && exec older-program --status
drive-gate opened-first
exec older-program "$@"
`;
// As the README has them, without what is said about them there.
const commands = readFileSync(join(here, "README.md"), "utf8").matchAll(/^ *`{3}sh\n(.*?)^ *`{3}$/gms);
const known = new Set([...commands].flatMap(([, block]) => block.split("\n")).map(line => line.replace(/\s+#.*/, "").trim()));

// Tells where the call is, and waits until it may go on.
const gate = `#!/bin/sh
[ -n "\${DRIVE_CALL-}" ] || exit 0
cd "$DRIVE/$DRIVE_CALL" || exit 1
read -r n < n
n=$((n + 1))
echo $n > n
echo "$1 $n" > at.new
mv at.new at
while read -r go < go && [ "$go" -lt $n ]; do /bin/sleep 0.004; done 2> /dev/null
exit 0
`;
const program = queue => `
[ "$1" = --status ] || [ "$1" = status ] && exec grep -l "^runs-${queue} " "$DRIVE"/*/at
drive-gate runs-${queue}
echo "ended 0" > "$DRIVE/$DRIVE_CALL/at"
`;

const names = ["a", "b", "c"];
const ended = ["Done", "Interrupted", "GaveUp", "Failed"];
const signals = ["SIGQUIT", "SIGINT", "SIGTERM", "SIGHUP"];
const LOOKS = 60;
const stages = {
  waits: "Waits",
  passed: "Passed",
  "goes-to-older-heavy.sh": "Passed",
  "goes-to-heavy.sh": "Called",
  "opened-first": { Opened: "First" },
  "opened-second": { Opened: "Second" },
  "runs-first": { Runs: "First" },
  "runs-second": { Runs: "Second" },
};
const is = (stage, name) => typeof stage === "object" && Object.hasOwn(stage, name);
const other = { First: "Second", Second: "First" };

class World {
  constructor(seed) {
    this.seed = seed;
    this.root = realpathSync(mkdtempSync(join(tmpdir(), "heavy-switch-")));
    this.bin = join(this.root, "bin");
    this.switch = join(this.root, "switch");
    // The name is in the arguments of the programs, so pgrep finds those of this run alone.
    this.programs = join(this.root, "programs-" + basename(this.root));
    this.drive = join(this.root, "calls");
    for (const folder of [this.bin, this.switch, this.programs, this.drive]) mkdirSync(folder);
    const put = (path, text) => {
      writeFileSync(path, text);
      chmodSync(path, 0o755);
    };
    put(join(this.bin, "heavy.sh"), first);
    put(join(this.switch, "drain.sh"), drain);
    put(join(this.switch, "heavy.sh"), second);
    put(join(this.programs, "drive-gate"), gate);
    put(join(this.programs, "sleep"), "#!/bin/sh\nexec drive-gate waits\n");
    put(join(this.programs, "id"), '#!/bin/sh\ndrive-gate opened-second\nexec /usr/bin/id "$@"\n');
    put(join(this.programs, "older-program"), "#!/bin/sh" + program("first"));
    put(join(this.programs, "heavy"), "#!/bin/sh" + program("second"));
    this.calls = Object.fromEntries(names.map(name => [name, { name, stage: "NotYet", marked: false, holds: "None", seen: "None", missed: false }]));
    this.present = "First";
    this.person = "Away";
    this.switches = 0;
    this.mishaps = 0;
  }

  dispose() {
    for (const { child, exit } of Object.values(this.calls)) if (child && !exit) child.kill("SIGKILL");
    rmSync(this.root, { recursive: true, force: true, maxRetries: 5 });
  }

  // ─── What is really there ────────────────────────────────────────────────

  script(name) {
    const path = join(this.bin, name);
    if (!existsSync(path)) return "Missing";
    try {
      accessSync(path, constants.X_OK);
    } catch {
      return "Missing";
    }
    const text = readFileSync(path, "utf8");
    if (text === "") return "Missing";
    if (text === first) return { Asks: "First" };
    if (text === second) return { Asks: "Second" };
    return text.includes(MARK) ? "Drain" : "HalfWritten";
  }

  view() {
    const calls = Object.values(this.calls).map(({ name, stage, marked, holds, seen, missed }) => [name, { stage, marked, holds, seen, missed }]);
    const { present, person, switches, mishaps } = this;
    return { calls: Object.fromEntries(calls), front: this.script("heavy.sh"), inner: this.script("older-heavy.sh"), present, person, switches, mishaps };
  }

  // ─── The calls ───────────────────────────────────────────────────────────

  at(call) {
    const [where, count] = readFileSync(join(this.drive, call.name, "at"), "utf8").trim().split(" ");
    return { where, count: Number(count) };
  }

  /** Until it comes to the next point, or has ended. */
  async settle(call) {
    const start = performance.now();
    for (;;) {
      // In this order, because it can still write and then end.
      const { exit } = call;
      const { where, count } = this.at(call);
      if (exit) {
        call.stage = this.end(call, exit, where);
        break;
      }
      if (count > call.released) {
        call.stage = stages[where];
        call.count = count;
        break;
      }
      if (performance.now() - start > 20_000) throw new Error(`${call.name} hangs after ${where}`);
      await sleep(1);
    }
    call.seen = "None";
    call.missed = false;
  }

  end(call, { code, signal }, where) {
    if (call.sent) {
      const asked = call.sent === "SIGQUIT" ? code === 131 : signal === call.sent;
      return asked ? "Interrupted" : "Failed";
    }
    if (where === "ended" && code === 0) return "Done";
    return code === 86 ? "GaveUp" : "Failed";
  }

  async begin(call) {
    const folder = join(this.drive, call.name);
    mkdirSync(folder);
    for (const [file, text] of [["n", "0"], ["go", "0"], ["at", "nowhere 0"]]) writeFileSync(join(folder, file), text + "\n");
    const env = { PATH: this.programs + ":/usr/bin:/bin", HOME: this.root, DRIVE: this.drive, DRIVE_CALL: call.name };
    if (call.marked) env.HEAVY_JOB = "of the caller";
    const path = this.seed % 2 ? "./heavy.sh" : join(this.bin, "heavy.sh");
    call.released = 0;
    const failed = () => (call.exit ??= { code: 127, signal: null });
    try {
      call.child = spawn(path, ["the", "command"], { cwd: this.bin, env, stdio: "ignore" });
      call.child.on("error", failed);
      call.child.on("exit", (code, signal) => (call.exit ??= { code, signal }));
    } catch {
      // Some of what is no script is told at once.
      failed();
    }
    await this.settle(call);
  }

  async goOn(call, points = 1) {
    call.released = call.count + points - 1;
    const go = join(this.drive, call.name, "go");
    writeFileSync(go + ".new", call.released + "\n");
    renameSync(go + ".new", go);
    await this.settle(call);
  }

  callFromInside(job, call, holds) {
    if (call.stage === "NotYet" && is(job.stage, "Runs")) Object.assign(call, { stage: "Called", marked: true, holds });
  }

  async look(call) {
    if (call.stage !== "Waits") return;
    const front = this.script("heavy.sh");
    const script = front === "Drain" && call.marked ? this.script("older-heavy.sh") : front;
    // Whoever writes it does so between any two looks.
    if (front === "HalfWritten") appendFileSync(join(this.bin, "heavy.sh"), "# and more\n");
    // One look of the model is the first of a minute, and the next one all others. The drain looks the same however often.
    await this.goOn(call, script === "Drain" ? 2 : script === "Missing" && call.missed ? LOOKS - 1 : 1);
    if (call.stage !== "Waits") return;
    // Only the shell knows what it has seen. It shows in what it does next.
    if (is(script, "Asks")) call.seen = { Some: script.Asks };
    call.missed = script === "Missing";
  }

  async interrupt(call) {
    if (call.stage !== "Waits") return;
    call.sent = signals[(this.seed + names.indexOf(call.name)) % signals.length];
    call.child.kill(call.sent);
    // Its sleep ends.
    await this.goOn(call);
  }

  // ─── The person ──────────────────────────────────────────────────────────

  type(line) {
    if (!known.has(line)) throw new Error("not in the README: " + line);
    const [file, before, after] = rules[fault] ?? [];
    let command = file === "README.md" && line === before ? after : line;
    // Real queues can run on this machine.
    const folder = basename(this.programs);
    command = command.replace("pgrep -fl heavy.py", `pgrep -fl ${folder}/older-program`).replace("pgrep -x heavy", `pgrep -f ${folder}/heavy`);
    const env = { PATH: "/usr/bin:/bin:/usr/sbin:/sbin:" + this.programs, HOME: this.root, SWITCH: this.switch, DRIVE: this.drive };
    // By its input, or pgrep would find this shell too.
    const { status, stdout, stderr } = spawnSync("/bin/sh", { cwd: this.bin, env, input: command + "\n", encoding: "utf8" });
    return { isWell: status === 0, told: stdout.trim(), stderr };
  }

  does(line) {
    const { isWell, stderr } = this.type(line);
    if (!isWell) throw new Error(line + ": " + stderr);
  }

  drain() {
    if (this.person !== "Away" || this.switches >= 2) return;
    if (this.script("older-heavy.sh") === "Missing") {
      this.does("ln heavy.sh older-heavy.sh");
    } else if (existsSync(join(this.bin, "closed-heavy.sh"))) {
      this.does("mv closed-heavy.sh before-heavy.sh");
      this.does("ln heavy.sh new && mv new older-heavy.sh");
    }
    this.does('install -m 755 "$SWITCH/drain.sh" new && mv new heavy.sh');
    this.person = "Drains";
  }

  close() {
    if (this.person !== "Drains") return;
    this.does("ln older-heavy.sh closed-heavy.sh");
    this.does('install -m 755 "$SWITCH/drain.sh" new && mv new older-heavy.sh');
    this.person = "Closed";
  }

  lookForShells() {
    if (this.person !== "Closed") return;
    this.person = this.type("lsof closed-heavy.sh").told === "" ? "SawNoShell" : "SawSomething";
  }

  lookForJobs() {
    if (this.person !== "SawNoShell") return;
    const byName = this.type(this.present === "First" ? "pgrep -fl heavy.py" : "pgrep -x heavy").told;
    const byItself = this.type("./older-heavy.sh --status").told;
    if (fault === undefined && (byName === "") !== (byItself === "")) throw new Error(`pgrep: ${byName}, status: ${byItself}`);
    this.person = byName === "" ? "SawNothing" : "SawSomething";
  }

  openAgain() {
    if (this.person !== "SawSomething") return;
    this.does("mv closed-heavy.sh older-heavy.sh");
    this.person = "Drains";
  }

  switchOver() {
    if (this.person !== "SawNothing") return;
    this.does(this.present === "First" ? 'install -m 755 "$SWITCH/heavy.sh" new && mv new heavy.sh' : "mv before-heavy.sh heavy.sh");
    this.present = other[this.present];
    this.switches += 1;
    this.person = "Away";
  }

  giveUp() {
    if (this.person === "Away") return;
    if (this.person !== "Drains") this.does("mv closed-heavy.sh older-heavy.sh");
    this.does("ln older-heavy.sh new && mv new heavy.sh");
    this.person = "Away";
  }

  mishap(happens) {
    if (this.script("heavy.sh") !== "Drain" || this.mishaps >= 1) return;
    rmSync(join(this.bin, "heavy.sh"));
    happens(join(this.bin, "heavy.sh"));
    this.mishaps += 1;
  }

  loseScript() {
    this.mishap(path => {
      const kind = this.seed % 3;
      if (kind === 1) writeFileSync(path, "", { mode: 0o755 });
      if (kind === 2) writeFileSync(path, second, { mode: 0o644 });
    });
  }

  async step(action, [one, two]) {
    const [call, inner] = [this.calls[one], this.calls[two]];
    const before = JSON.stringify(this.view());
    switch (action.split("::").at(-1)) {
      case "call":
        if (call.stage === "NotYet") call.stage = "Called";
        break;
      case "job_calls_and_waits":
        this.callFromInside(call, inner, { Some: one });
        break;
      case "job_calls_and_goes_on":
        this.callFromInside(call, inner, "None");
        break;
      case "open_script":
        if (call.stage === "Called") await (call.child ? this.goOn(call) : this.begin(call));
        break;
      case "open_inner":
        if (call.stage === "Passed") await this.goOn(call);
        break;
      case "ask":
        if (is(call.stage, "Opened")) await this.goOn(call);
        break;
      case "end": {
        const isHeld = Object.values(this.calls).some(({ holds, stage }) => holds.Some === one && !ended.includes(stage));
        if (is(call.stage, "Runs") && !isHeld) await this.goOn(call);
        break;
      }
      case "interrupt":
        await this.interrupt(call);
        break;
      case "look":
        await this.look(call);
        break;
      case "drain":
        this.drain();
        break;
      case "close":
        this.close();
        break;
      case "look_for_shells":
        this.lookForShells();
        break;
      case "look_for_jobs":
        this.lookForJobs();
        break;
      case "open_again":
        this.openAgain();
        break;
      case "look_again":
        // Only in models of a person who does not open it again.
        break;
      case "switch":
        this.switchOver();
        break;
      case "give_up":
        this.giveUp();
        break;
      case "lose_script":
        this.loseScript();
        break;
      case "write_into_script":
        this.mishap(path => writeFileSync(path, "#!/bin/sh\n# The first part\n", { mode: 0o755 }));
        break;
      case "put_it_back":
        if (["Missing", "HalfWritten"].includes(this.script("heavy.sh"))) this.does('install -m 755 "$SWITCH/drain.sh" new && mv new heavy.sh');
        break;
      default:
        throw new Error("the driver does not know " + action);
    }
    const state = this.view();
    return { outcome: JSON.stringify(state) === before ? "refused" : "took", state };
  }
}

let world;
process.on("exit", () => world?.dispose());
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  let answer;
  if (request.op === "reset") {
    world?.dispose();
    world = new World(request.seed);
    answer = { state: world.view() };
  } else {
    answer = await world.step(request.action, request.args);
  }
  console.log(JSON.stringify(answer));
}
process.exit();

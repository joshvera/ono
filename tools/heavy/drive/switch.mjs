// Spock's driver for specs/heavy-switch.spock. The scripts are those in tools/heavy/switch, run by real shells, with the real lsof and
// pgrep. Both queues are played by small programs, which are as strict as real ones in what a caller gets and what a look can find.
//
// Every process stops at each point that the model names, until the driver lets it go on. Most of these points are programs that the
// scripts call anyway (sleep, id). For the others, a line is put into the copies of drain.sh and switch.sh that run here.
// The first argument is the name of a rule that is broken in these copies, or `none`. The second one says how many switches there are.
import { spawn } from "node:child_process";
import { accessSync, appendFileSync, chmodSync, constants, existsSync, mkdirSync, mkdtempSync, openSync, closeSync, readFileSync, realpathSync, renameSync, rmdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import process from "node:process";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";

// [file, text that occurs once, replacement]
const rules = {
  lets_inner_calls_wait: ["drain.sh", "drain_passes=${HEAVY_JOB:+yes}", "drain_passes="],
  passes_long_questions_on: ["drain.sh", 'if [ "$#" = 1 ] && [ "$1" = --status ]', 'if [ "${1-}" = --status ]'],
  // As it was at first.
  answers_while_closed: ["drain.sh", 'if [ "$#" = 1 ] && [ "$1" = --status ]; then\n', 'if [ "${1-}" = --status ]; then\n  [ "${0##*/}" != older-heavy.sh ] || exec "$drain_folder/closed-heavy.sh" "$@"\n'],
  ignores_that_it_is_closed: ["drain.sh", ' && [ "${0##*/}" != older-heavy.sh ]', ' && [ -e "$drain_folder/older-heavy.sh" ]'],
  ignores_that_it_is_open_again: ["drain.sh", "case $drain_passes$drain_now in", "case $drain_now in"],
  takes_what_it_sees_first: ["drain.sh", '"$drain_seen") ', "*) "],
  takes_another_drain_for_the_switch: ["drain.sh", '    *": heavy-waits-for-the-switch"*) ;;\n', ""],
  takes_what_nobody_may_run: ["drain.sh", ' || [ ! -x "$drain_at" ]', ""],
  waits_for_a_script_for_ever: ["drain.sh", '[ "$drain_left" -gt 0 ] && continue', "continue"],
  ignores_quit: ["drain.sh", 'trap "exit 131" QUIT\n', ""],
  copies_the_older_script: ["switch.sh", 'ln "$1" new-heavy.sh', 'cp "$1" new-heavy.sh'],
  only_looks: ["switch.sh", "  copy drain.sh older-heavy.sh\n", ""],
  ignores_the_shells: ["switch.sh", '[ "$shells" = "$$" ] || left', '[ -n "$shells" ] || left'],
  ignores_the_programs: ["switch.sh", '[ -z "$programs" ] || left', '[ -z "" ] || left'],
  ignores_what_the_queue_says: ["switch.sh", "told=$(./closed-heavy.sh --status)", 'told="reserved: 0 "'],
  goes_back_with_the_script_of_the_first: ["switch.sh", "  link heavy.sh older-heavy.sh\n", "  [ -e older-heavy.sh ] || link heavy.sh older-heavy.sh\n  cmp -s older-heavy.sh \"$scripts/drain.sh\" && link before-heavy.sh older-heavy.sh\n"],
  stays_closed: ["switch.sh", "    link closed-heavy.sh older-heavy.sh\n    rm", "    rm"],
  opens_after_the_switch: ["switch.sh", "  # Nobody may open it again now, whatever happens.\n  is_closed=\n", ""],
  lets_two_work_at_once: ["switch.sh", "mkdir heavy-switching || stop", "mkdir -p heavy-switching || stop"],
};

const here = resolve(import.meta.dirname, "..");
const fault = process.argv[2] === "none" ? undefined : process.argv[2];
const SWITCHES = Number(process.argv[3] ?? 2);
if (fault !== undefined && !Object.hasOwn(rules, fault)) throw new Error("no rule is called " + fault);
function replaceOnce(source, before, after) {
  if (source.split(before).length !== 2) throw new Error("not there, or not once: " + before);
  return source.replace(before, () => after);
}
function broken(file) {
  const source = readFileSync(join(here, "switch", file), "utf8");
  const [changed, before, after] = rules[fault] ?? [];
  return changed === file ? replaceOnce(source, before, after) : source;
}

const MARK = ": heavy-waits-for-the-switch";
let drain = broken("drain.sh");
drain = replaceOnce(drain, 'exec "$drain_folder/older-heavy.sh"', 'drive-gate passed; exec "$drain_folder/older-heavy.sh"');
drain = replaceOnce(drain, 'exec "$drain_at"', 'drive-gate "goes-to-${drain_at##*/}"; exec "$drain_at"');
let switching = broken("switch.sh");
for (const [before, point] of [
  ["  exec 9< closed-heavy.sh\n", "closed"],
  ["  # Not all that have the name somewhere", "saw-no-shell"],
  ["  told=", "saw-no-program"],
  ["  case $queue in\n    older)\n      link", "saw-nothing"],
  ['  if [ -n "$is_closed" ]; then\n', undefined],
]) {
  const gated = point ? `  drive-gate ${point}\n${before}` : before + "    drive-gate saw-something\n";
  switching = replaceOnce(switching, before, gated);
}
const second = readFileSync(join(here, "switch/heavy.sh"), "utf8");
const first = `#!/bin/sh
drive-gate opened-first
exec /bin/sh "$(dirname "$0")/heavy.py" "$@"
`;

// Tells where the call is, and waits until it may go on. The person stops at points of switch.sh only.
const gate = `#!/bin/sh
[ -n "\${DRIVE_CALL-}" ] || exit 0
case $DRIVE_CALL:$1 in person*:opened-*) exit 0 ;; esac
cd "$DRIVE/$DRIVE_CALL" || exit 1
read -r n < n
n=$((n + 1))
echo $n > n
echo "$1 $n" > at.new
mv at.new at
while read -r go < go && [ "$go" -lt $n ]; do /bin/sleep 0.004; done 2> /dev/null
exit 0
`;

/** Each job is a folder with the name of its call. Which processes it has left behind, the driver says in `members`. */
const program = queue => `
jobs=$DRIVE/${queue}
is_there() { kill -0 "$(cat "$1" 2> /dev/null)" 2> /dev/null; }
is_looked_after() { is_there "$1/program" || is_there "$1/guard"; }
# What a job has left behind holds its lock too.
is_held() { is_looked_after "$1" || is_there "$1/command" || [ -n "$(ls "$1/members" 2> /dev/null)" ]; }
if [ "$#" = 1 ] && [ "$1" = --status ]; then
  found=
  for job in "$jobs"/*/; do
    if is_held "$job"; then found="$found $(basename "$job")"; fi
  done
  if [ -z "$found" ]; then echo "reserved: 0 of 9 jobs"; else printf 'reserved: some of 9 jobs\\n%s\\n' "$found"; fi
  exit
fi
drive-gate starts-${queue}
outer=$jobs/\${HEAVY_JOB#* }
if [ "\${HEAVY_JOB%% *}" = ${queue} ] && [ -d "$outer" ] && is_held "$outer"; then
  if [ "$(cat "$outer/state")" = running ] && is_looked_after "$outer"; then exec "$@"; fi
  exit 86
fi
job=$jobs/$DRIVE_CALL
mkdir "$job" "$job/members"
echo $$ > "$job/program"
echo running > "$job/state"
HEAVY_JOB="${queue} $DRIVE_CALL" "$@" &
echo $! > "$job/command"
command=$!
(
  while [ -d "$job" ]; do
    if [ "$(cat "$job/state" 2> /dev/null)" = leftover ] && { [ -e "$job/released" ] || [ -z "$(ls "$job/members")" ]; }; then rm -rf "$job"; fi
    /bin/sleep 0.01
  done
) 2> /dev/null &
echo $! > "$job/guard"
wait $command
code=$?
if [ -n "$(ls "$job/members")" ]; then echo leftover > "$job/state.new"; mv "$job/state.new" "$job/state"; else rm -rf "$job"; fi
exit $code
`;
// Inside a job, a call has the mark that it came with.
const job = `#!/bin/sh
echo "$HEAVY_JOB" > "$DRIVE/$DRIVE_CALL/mark"
where=runs
[ "$HEAVY_JOB" != "$DRIVE_MARK" ] || where=inside
drive-gate $where-\${HEAVY_JOB%% *}
cd "$DRIVE/$DRIVE_CALL" && echo "ended 0" > at.new && mv at.new at
`;
const heavy = `#!/bin/sh
word=$1
shift
if [ "$word" = status ]; then set -- --status; else shift; fi
${program("second")}`;
// Real queues can run on this machine, and those here are shell scripts, which have no name of their own on macOS.
const pgrep = `#!/bin/sh
[ "$*" != "-x heavy" ] || set -- -f "^/bin/sh $DRIVE_ROOT/programs/heavy run "
found=$(/usr/bin/pgrep "$@") || exit
code=1
for pid in $found; do
  case $(ps -ww -o command= -p "$pid") in *"\${DRIVE_ROOT##*/}"*) echo "$pid"; code=0 ;; esac
done
exit $code
`;

const names = ["a", "b", "c"];
const ended = ["Done", "Interrupted", "GaveUp", "Failed"];
const signals = ["SIGQUIT", "SIGINT", "SIGTERM", "SIGHUP"];
const LOOKS = 60;
const queues = { first: "First", second: "Second" };
const stages = {
  waits: "Waits",
  passed: "Passed",
  "goes-to-older-heavy.sh": "Passed",
  "goes-to-heavy.sh": "Called",
  ...Object.fromEntries(Object.entries(queues).flatMap(([name, queue]) => [
    ["opened-" + name, { Opened: queue }],
    ["starts-" + name, { Starts: queue }],
    ["runs-" + name, { Runs: queue }],
    ["inside-" + name, { Inside: queue }],
  ])),
};
const persons = { closed: "Closed", "saw-no-shell": "SawNoShell", "saw-no-program": "SawNoProgram", "saw-nothing": "SawNothing", "saw-something": "SawSomething" };
const words = { Command: ["the", "command"], Question: ["--status"], LongQuestion: ["--status", "--json"] };
const is = (stage, name) => typeof stage === "object" && Object.hasOwn(stage, name);
const other = { First: "Second", Second: "First" };

function runs(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function until(what, isSo) {
  const start = performance.now();
  while (!isSo()) {
    if (performance.now() - start > 20_000) throw new Error("never happened: " + what);
    await sleep(1);
  }
}

class World {
  constructor(seed) {
    this.seed = seed;
    this.root = realpathSync(mkdtempSync(join(tmpdir(), "heavy-switch-")));
    this.bin = join(this.root, "bin");
    this.switch = join(this.root, "switch");
    this.programs = join(this.root, "programs");
    this.drive = join(this.root, "calls");
    for (const folder of [this.bin, this.switch, this.programs, this.drive, join(this.drive, "first"), join(this.drive, "second")]) mkdirSync(folder);
    const put = (path, text) => {
      writeFileSync(path, text);
      chmodSync(path, 0o755);
    };
    put(join(this.bin, "heavy.sh"), first);
    put(join(this.bin, "heavy.py"), program("first"));
    put(join(this.switch, "drain.sh"), drain);
    put(join(this.switch, "heavy.sh"), second);
    put(join(this.switch, "switch.sh"), switching);
    put(join(this.programs, "drive-gate"), gate);
    put(join(this.programs, "sleep"), "#!/bin/sh\nexec drive-gate waits\n");
    put(join(this.programs, "id"), '#!/bin/sh\ndrive-gate opened-second\nexec /usr/bin/id "$@"\n');
    put(join(this.programs, "heavy"), heavy);
    put(join(this.programs, "pgrep"), pgrep);
    // The first queue takes a long question for this one.
    for (const name of ["the", "--status"]) put(join(this.programs, name), job);
    this.calls = Object.fromEntries(names.map(name => [name, { name, stage: "NotYet", words: "Command", marked: "None", holds: "None", seen: "None", missed: false }]));
    this.present = "First";
    this.person = "Away";
    this.tries = 0;
    this.switches = 0;
    this.mishaps = 0;
  }

  dispose() {
    for (const { child, exit, orphan } of [...Object.values(this.calls), this.switcher ?? {}]) {
      if (child && !exit) child.kill("SIGKILL");
      if (orphan && runs(orphan)) process.kill(orphan, "SIGKILL");
    }
    // Whatever waits at a point, and each guard, ends without its files.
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
    const calls = Object.values(this.calls).map(({ name, stage, words, marked, holds, seen, missed }) => [name, { stage, words, marked, holds, seen, missed }]);
    const { present, person, switches, mishaps } = this;
    return { calls: Object.fromEntries(calls), front: this.script("heavy.sh"), inner: this.script("older-heavy.sh"), present, person, switches, mishaps };
  }

  // ─── Processes that stop at each point ───────────────────────────────────

  read(call, file) {
    return readFileSync(join(this.drive, call.folder, file), "utf8").trim();
  }

  at(call) {
    const [where, count] = this.read(call, "at").split(" ");
    return { where, count: Number(count) };
  }

  begin(call, path, args, env = {}) {
    const folder = join(this.drive, call.folder);
    mkdirSync(folder);
    for (const [file, text] of [["n", "0"], ["go", "0"], ["at", "nowhere 0"]]) writeFileSync(join(folder, file), text + "\n");
    call.released = 0;
    const output = openSync(join(folder, "output"), "w");
    const failed = () => (call.exit ??= { code: 127, signal: null });
    try {
      call.child = spawn(path, args, {
        cwd: this.bin,
        env: { PATH: this.programs + ":/usr/bin:/bin:/usr/sbin:/sbin", HOME: this.root, DRIVE: this.drive, DRIVE_ROOT: this.root, DRIVE_CALL: call.folder, ...env },
        stdio: ["ignore", output, output],
      });
      call.child.on("error", failed);
      call.child.on("exit", (code, signal) => (call.exit ??= { code, signal }));
    } catch {
      // Some of what is no script is told at once.
      failed();
    }
    closeSync(output);
  }

  release(call, points = 1) {
    call.released = call.count + points - 1;
    const go = join(this.drive, call.folder, "go");
    writeFileSync(go + ".new", call.released + "\n");
    renameSync(go + ".new", go);
  }

  /** Where it comes to next, or how it ended. */
  async arrive(call) {
    let found;
    await until(call.folder + " gets on", () => {
      // In this order, because it can still write and then end.
      const { exit } = call;
      const { where, count } = this.at(call);
      if (exit) return (found = { where, exit });
      if (!(count > call.released)) return false;
      call.count = count;
      return (found = { where });
    });
    return found;
  }

  // ─── The calls ───────────────────────────────────────────────────────────

  async settle(call) {
    const { where, exit } = await this.arrive(call);
    call.stage = exit ? this.end(call, exit, where) : stages[where];
    if (call.stage === undefined) throw new Error("the model does not name " + where);
    call.seen = "None";
    call.missed = false;
    await this.leave(call);
  }

  end(call, { code, signal }, where) {
    if (call.sent) {
      const asked = call.sent === "SIGQUIT" ? code === 131 : signal === call.sent;
      return asked ? "Interrupted" : "Failed";
    }
    if (where === "waits" && code === 86) return "GaveUp";
    if (code !== 0) return "Failed";
    if (where.startsWith("opened-")) return /^reserved: /m.test(this.read(call, "output")) ? "Done" : "Failed";
    if (where !== "ended") return "Failed";
    const queue = Object.keys(queues).find(name => existsSync(this.job(name, call.name)));
    return queue ? { Leaves: queues[queue] } : "Done";
  }

  job(queue, name) {
    return join(this.drive, queue, name);
  }

  /** The guard of the job that it came from sees that it is gone. */
  async leave(call) {
    if (!ended.includes(call.stage) || !call.mark) return;
    const [queue, name] = call.mark.split(" ");
    const outer = this.job(queue, name);
    rmSync(join(outer, "members", call.name), { force: true });
    const { stage } = this.calls[name];
    if (!(is(stage, "Leaves") || is(stage, "Remains")) || this.hasLeft(outer)) return;
    if (is(stage, "Leaves")) await until("the guard ends", () => !existsSync(outer));
    this.calls[name].stage = "Done";
  }

  hasLeft(job) {
    return names.some(name => existsSync(join(job, "members", name)));
  }

  async openScript(call) {
    call.folder = call.name;
    const path = this.seed % 2 ? join("..", "..", basename(this.root), "bin", "heavy.sh") : join(this.bin, "heavy.sh");
    this.begin(call, path, words[call.words], call.mark ? { HEAVY_JOB: call.mark, DRIVE_MARK: call.mark } : { DRIVE_MARK: "none" });
    await this.settle(call);
  }

  async goOn(call, points) {
    this.release(call, points);
    await this.settle(call);
  }

  callFromInside(job, call, holds) {
    const runs = ["Runs", "Inside", "Unguarded"].some(stage => is(job.stage, stage));
    if (call.stage !== "NotYet" || !runs) return;
    // What the job has in its environment, which is that of the outer job inside of one.
    call.mark = this.read(job, "mark");
    const [queue, name] = call.mark.split(" ");
    const members = join(this.job(queue, name), "members");
    if (existsSync(members)) writeFileSync(join(members, call.name), "");
    Object.assign(call, { stage: "Called", marked: { Some: name }, holds });
  }

  async endCommand(call) {
    const isHeld = Object.values(this.calls).some(({ holds, stage }) => holds.Some === call.name && !ended.includes(stage));
    if (isHeld) return;
    if (is(call.stage, "Runs") || is(call.stage, "Inside")) return this.goOn(call);
    if (!is(call.stage, "Unguarded")) return;
    this.release(call);
    await until("the command ends", () => this.at(call).where === "ended" && !runs(call.orphan));
    const { Unguarded: queue } = call.stage;
    call.stage = this.hasLeft(this.job(queue.toLowerCase(), call.name)) ? { Remains: queue } : "Done";
    await this.leave(call);
  }

  async loseProgram(call) {
    if (!is(call.stage, "Runs")) return;
    const { Runs: queue } = call.stage;
    const job = this.job(queue.toLowerCase(), call.name);
    const pid = name => Number(readFileSync(join(job, name), "utf8"));
    await until("it has a guard", () => existsSync(join(job, "guard")) && pid("guard") > 0);
    call.orphan = pid("command");
    process.kill(pid("guard"), "SIGKILL");
    call.child.kill("SIGKILL");
    await until("its program is gone", () => call.exit);
    call.stage = { Unguarded: queue };
  }

  async releaseLeftovers(call) {
    if (!is(call.stage, "Leaves")) return;
    const job = this.job(call.stage.Leaves.toLowerCase(), call.name);
    writeFileSync(join(job, "released"), "");
    await until("the guard ends", () => !existsSync(job));
    call.stage = "Done";
    await this.leave(call);
  }

  async look(call) {
    if (call.stage !== "Waits") return;
    const front = this.script("heavy.sh");
    const passes = call.mark || call.words === "Question";
    const script = front === "Drain" && passes ? this.script("older-heavy.sh") : front;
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

  /** Whether the script does it, or sees by itself that this is not the time for it. */
  async calls_switch(word) {
    const switcher = { folder: "person-" + ++this.tries };
    this.begin(switcher, join(this.switch, "switch.sh"), [word, this.bin]);
    const { where, exit } = await this.arrive(switcher);
    if (exit) {
      return exit.code === 0 || (exit.code !== 2 && this.isLost(switcher));
    }
    this.switcher = switcher;
    this.person = persons[where];
    return true;
  }

  /** The model knows no such end, so the person is not where it expects them. */
  isLost(switcher) {
    console.error("switch.sh:", switcher.exit, this.read(switcher, "output"));
    return true;
  }

  async drain() {
    if (this.switches < SWITCHES && (await this.calls_switch("drain"))) this.person = "Drains";
  }

  async giveUp() {
    if (await this.calls_switch("give-up")) this.person = "Away";
  }

  async goOnWithSwitch(...from) {
    if (!from.includes(this.person)) return;
    this.release(this.switcher);
    const { where, exit } = await this.arrive(this.switcher);
    if (!exit) {
      this.person = persons[where];
    } else if (exit.code === 0) {
      this.person = "Away";
      this.present = other[this.present];
      this.switches += 1;
    } else if (exit.code === 3) {
      this.person = "Drains";
    } else {
      this.isLost(this.switcher);
      this.person = "Away";
    }
  }

  async stop() {
    if (!["Closed", "SawNoShell", "SawNoProgram"].includes(this.person)) return;
    this.switcher.child.kill(signals[1 + (this.seed % 3)]);
    for (let exit; !exit; ) {
      this.release(this.switcher);
      ({ exit } = await this.arrive(this.switcher));
    }
    this.person = "Drains";
  }

  async kill() {
    if (!Object.values(persons).includes(this.person)) return;
    this.switcher.child.kill("SIGKILL");
    await until("switch.sh is gone", () => this.switcher.exit);
    this.release(this.switcher);
    // As the next one says.
    rmdirSync(join(this.bin, "heavy-switching"));
    this.person = "LeftClosed";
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

  putItBack() {
    if (!["Missing", "HalfWritten"].includes(this.script("heavy.sh"))) return;
    const path = join(this.bin, "heavy.sh");
    writeFileSync(path + ".new", drain, { mode: 0o755 });
    renameSync(path + ".new", path);
  }

  async step(action, [one, two]) {
    const [call, inner] = [this.calls[one], this.calls[two]];
    const before = JSON.stringify(this.view());
    switch (action.split("::").at(-1)) {
      case "call":
        if (call.stage === "NotYet") Object.assign(call, { stage: "Called", words: two ?? "Command" });
        break;
      case "job_calls_and_waits":
        this.callFromInside(call, inner, { Some: one });
        break;
      case "job_calls_and_goes_on":
        this.callFromInside(call, inner, "None");
        break;
      case "open_script":
        if (call.stage === "Called") await (call.child ? this.goOn(call) : this.openScript(call));
        break;
      case "open_inner":
        if (call.stage === "Passed") await this.goOn(call);
        break;
      case "ask":
        if (is(call.stage, "Opened")) await this.goOn(call);
        break;
      case "enter":
        if (is(call.stage, "Starts")) await this.goOn(call);
        break;
      case "end":
        await this.endCommand(call);
        break;
      case "release":
        await this.releaseLeftovers(call);
        break;
      case "lose_program":
        await this.loseProgram(call);
        break;
      case "interrupt":
        await this.interrupt(call);
        break;
      case "look":
        await this.look(call);
        break;
      case "drain":
        await this.drain();
        break;
      case "close":
        await this.calls_switch("finish");
        break;
      case "look_for_shells":
        await this.goOnWithSwitch("Closed");
        break;
      case "look_for_programs":
        await this.goOnWithSwitch("SawNoShell");
        break;
      case "ask_the_queue":
        await this.goOnWithSwitch("SawNoProgram");
        break;
      case "open_again":
        await this.goOnWithSwitch("SawSomething");
        break;
      case "switch":
        await this.goOnWithSwitch("SawNothing");
        break;
      case "stop":
        await this.stop();
        break;
      case "kill":
        await this.kill();
        break;
      case "give_up":
        await this.giveUp();
        break;
      case "lose_script":
        this.loseScript();
        break;
      case "write_into_script":
        this.mishap(path => writeFileSync(path, "#!/bin/sh\n# The first part\n", { mode: 0o755 }));
        break;
      case "put_it_back":
        this.putItBack();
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

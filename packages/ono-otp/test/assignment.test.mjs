// What each session is told of its project: the shared instructions, and those of the role it has now.
import assert from "node:assert/strict";
import { test } from "node:test";
import { restored } from "../src/restart.ts";
import { Account } from "./helpers.mjs";

const SHARED = "Keep builds green.";
const LEAD = "Merge what is green.";
const CREW = "Push to a branch.";
const forOrchestrator = `${SHARED}\n\nFor this project's orchestrator only:\n${LEAD}`;
const forWorkers = `${SHARED}\n\nFor this project's workers only:\n${CREW}`;

/** A team whose project has all three texts. */
function briefed() {
  const account = Account.team();
  account.run("projects_update", {
    projectId: account.projectId, instructions: SHARED, orchestratorInstructions: LEAD, workerInstructions: CREW,
  });
  const told = id => account.state.sessions.get(id).assignment;
  const newest = () => [...account.state.sessions.keys()].at(-1);
  return Object.assign(account, { told, newest });
}
const roleAndText = ({ role, instructions }) => [role, instructions];
/** What onod is sent for one session in one step. Nothing else may come before the assignment, since onod can act on it at once. */
const stepFor = (account, id) => account.effects.filter(effect => (effect.session ?? effect.delivery?.session) === id);
const sentTo = account => account.sent("assign").map(({ session }) => session);

test("each role is given the shared instructions and its own", () => {
  const account = briefed();
  assert.deepEqual(roleAndText(account.told(account.orchestrator)), ["orchestrator", forOrchestrator]);
  assert.deepEqual(roleAndText(account.told(account.worker)), ["worker", forWorkers]);
  const opened = account.open(account.projectId);
  assert.deepEqual(roleAndText(account.told(opened)), ["worker", forWorkers]);
});

test("a handover gives both sessions the text of their new role, ahead of any prompt", () => {
  const account = briefed();
  const { projectId, orchestrator, worker, told } = account;
  account.ready(worker);
  account.prompt(orchestrator, "for the role");
  account.run("projects_orchestrate", { projectId, session: worker });
  assert.deepEqual(roleAndText(told(worker)), ["orchestrator", forOrchestrator]);
  assert.deepEqual(roleAndText(told(orchestrator)), ["worker", forWorkers]);
  assert.deepEqual(account.sent("assign").map(({ session, assignment }) => [session, assignment.instructions]),
    [[worker, forOrchestrator], [orchestrator, forWorkers]]);
  const order = account.effects.map(({ type }) => type).filter(type => type === "assign" || type === "deliver");
  assert.deepEqual(order, ["assign", "assign", "deliver"]);
});

test("a role without a text of its own is taken back all the same", () => {
  const account = briefed();
  const { projectId, orchestrator, worker, told } = account;
  account.run("projects_update", { projectId, instructions: "", workerInstructions: "" });
  assert.equal(told(orchestrator).instructions, `For this project's orchestrator only:\n${LEAD}`);
  const { revision } = told(orchestrator);
  account.run("projects_orchestrate", { projectId, session: worker });
  assert.deepEqual(told(orchestrator), { role: "worker", projectId, projectName: "Ono", instructions: "", revision: revision + 1 });
});

test("a text for one role reaches that role only", () => {
  const account = briefed();
  const { projectId, orchestrator, worker, told } = account;
  for (const [field, reader, other] of [
    ["orchestratorInstructions", orchestrator, worker], ["workerInstructions", worker, orchestrator],
  ]) {
    const [before, untouched] = [told(reader).revision, told(other)];
    account.run("projects_update", { projectId, [field]: "Something new." });
    assert.deepEqual(sentTo(account), [reader]);
    assert.equal(told(reader).revision, before + 1);
    assert.match(told(reader).instructions, /Something new\.$/);
    assert.equal(told(other), untouched);
    // Once more the same is no news.
    account.run("projects_update", { projectId, [field]: "Something new." });
    assert.deepEqual(sentTo(account), []);
  }
  account.run("projects_update", { projectId, instructions: "For all." });
  assert.deepEqual(sentTo(account).sort(), [orchestrator, worker].sort());
});

test("a session that leaves the project leaves its texts behind, and comes back as a worker", () => {
  const account = briefed();
  const { projectId, orchestrator, told } = account;
  account.run("projects_move", { sessions: [orchestrator], projectId: null });
  assert.deepEqual(roleAndText(told(orchestrator)), ["worker", ""]);
  account.run("projects_move", { sessions: [orchestrator], projectId });
  assert.deepEqual(roleAndText(told(orchestrator)), ["worker", forWorkers]);
});

test("a resumed orchestrator is a worker with the workers' text, and one that ono restarts has its own again", () => {
  for (const isRestart of [false, true]) {
    const account = briefed();
    const { orchestrator, told, newest } = account;
    account.end(orchestrator);
    if (isRestart) account.must({ type: "restart", session: orchestrator });
    else account.run("agents_wake", { agentId: orchestrator });
    assert.equal(account.state.sessions.get(newest()).resumedFrom, orchestrator);
    assert.deepEqual(roleAndText(told(newest())), isRestart ? ["orchestrator", forOrchestrator] : ["worker", forWorkers]);
    // onod opens the tab as soon as it hears of it, so the text of another role must not be there before.
    const [first, second, ...rest] = stepFor(account, newest());
    assert.deepEqual([first.type, first.assignment], ["assign", told(newest())]);
    assert.equal(first.assignment.revision, 1);
    assert.deepEqual([second.type, second.command.name, rest], ["host_command", "agents_wake", []]);
    if (isRestart) assert.equal(restored(account.state, orchestrator).role, "new");
  }
});

test("a session in no project that is given the role is never told that it is a worker", () => {
  const account = briefed();
  const { projectId, orchestrator, told } = account;
  const free = account.open(null);
  const { revision } = told(free);
  account.run("projects_orchestrate", { projectId, session: free });
  assert.deepEqual(roleAndText(told(free)), ["orchestrator", forOrchestrator]);
  assert.deepEqual(stepFor(account, free), [{ type: "assign", session: free, assignment: told(free) }]);
  assert.equal(told(free).revision, revision + 1);
  assert.deepEqual(roleAndText(told(orchestrator)), ["worker", forWorkers]);
});

test("an orchestrator that is moved to another project is a worker there, with nothing of the first one", () => {
  const otherText = "Elsewhere.\n\nFor this project's workers only:\nBe slow.";
  const texts = { instructions: "Elsewhere.", orchestratorInstructions: "Lead slowly.", workerInstructions: "Be slow." };
  for (const isNew of [false, true]) {
    const account = briefed();
    const { projectId, orchestrator, worker, told } = account;
    const untouched = told(worker);
    if (isNew) account.run("projects_create", { name: "Other", ...texts, sessions: [orchestrator] });
    else {
      account.run("projects_create", { name: "Other", ...texts });
      account.run("projects_move", { sessions: [orchestrator], projectId: [...account.state.projects.keys()].at(-1) });
    }
    const other = [...account.state.projects.keys()].at(-1);
    const { revision: _revision, ...assignment } = told(orchestrator);
    assert.deepEqual(assignment, { role: "worker", projectId: other, projectName: "Other", instructions: otherText });
    assert.deepEqual(stepFor(account, orchestrator), [{ type: "assign", session: orchestrator, assignment: told(orchestrator) }]);
    assert.equal(account.state.projects.get(projectId).orchestrator, "vacant");
    assert.equal(told(worker), untouched);
    // It can lead there, and an edit of the first project no longer concerns it.
    account.run("projects_orchestrate", { projectId: other, session: orchestrator });
    assert.match(told(orchestrator).instructions, /orchestrator only:\nLead slowly\.$/);
    account.run("projects_update", { projectId, orchestratorInstructions: "New.", instructions: "New." });
    assert.deepEqual(sentTo(account), [worker]);
  }
});

test("an adopted agent is given the text of the role that it takes", () => {
  for (const orchestrator of [false, true]) {
    const account = briefed();
    const { projectId } = account;
    if (orchestrator) account.end(account.orchestrator);
    account.must({ type: "connection", host: { id: "h", online: true, features: ["effort", "names", "adopt"] } });
    account.must({ type: "found", host: "h", agents: [{ session: "s", harness: "codex", workspace: null, label: null }] });
    assert.ok(account.run("agents_adopt", { host: "h", agentId: "s", projectId, orchestrator }));
    assert.deepEqual(roleAndText(account.told("s")), orchestrator ? ["orchestrator", forOrchestrator] : ["worker", forWorkers]);
  }
});

test("a project from before there were texts for a role tells everybody the shared one as it is", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const shared = "  Two lines,\nand a blank one.\n\n";
  account.run("projects_update", { projectId, instructions: shared });
  const project = account.state.projects.get(projectId);
  assert.equal("orchestratorInstructions" in project || "workerInstructions" in project, false);
  for (const id of [orchestrator, worker]) assert.equal(account.state.sessions.get(id).assignment.instructions, shared);
  // Nothing goes out again only because the code is new.
  account.run("projects_update", { projectId, icon: "star", instructions: shared });
  assert.deepEqual(sentTo(account), []);
  // A caller that does not know of them leaves them alone.
  account.run("projects_update", { projectId, orchestratorInstructions: LEAD });
  account.run("projects_update", { projectId, instructions: SHARED });
  assert.equal(account.state.sessions.get(orchestrator).assignment.instructions, forOrchestrator);
  // Blank is none.
  account.run("projects_update", { projectId, orchestratorInstructions: " \n" });
  assert.equal(account.state.sessions.get(orchestrator).assignment.instructions, SHARED);
});

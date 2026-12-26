// GitHub as `gh` shows it: the raw JSON for each call, so the tests go through the real parser.
export const MINUTE = 60_000;
export const REPO = "joshvera/ono-sendai";
export const START = Date.parse("2026-12-24T12:00:00Z");
export const sha = digit => String(digit).repeat(40).slice(0, 40);
const iso = at => new Date(at).toISOString().replace(".000Z", "Z");

export class Hub {
  now = START;
  /** Set to make every call fail. */
  error = null;
  calls = [];
  prs = new Map();
  #ids = 0;
  /** The default branch, by SHA, the head last. `parents` has the first parent first. */
  #commits = new Map();
  #head = null;
  /** By branch: `protection` and `rules` as their two answers have them, or an `error`. A branch without requires nothing. */
  branches = new Map();
  /** Set to make only the calls about branches fail. */
  branchError = null;

  /** Workflow runs of any repository, by number: their attempts, the first one first. */
  runs = new Map();
  /** Set to make only the calls about runs fail, or only those about their jobs. */
  runError = null;
  jobsError = null;
  /** How many calls GitHub still allows this hour. Asking for that is free. */
  remaining = 4_000;
  /** The calls that count, by path. */
  get runCalls() { return this.calls.map(([, path]) => path).filter(path => path.includes("/actions/runs/")); }

  /** Adds an attempt to a run. Without a conclusion it still runs. Each job is a conclusion, or null. */
  attempt(run, { conclusion = null, jobs = [null] } = {}) {
    this.runs.set(run, [...this.runs.get(run) ?? [], { conclusion, jobs }]);
  }
  /** Changes the latest attempt. */
  changeRun(run, fields) { Object.assign(this.runs.get(run).at(-1), fields); }

  /** "repos/o/r/actions/runs/7", then nothing, "/attempts/1" or "/attempts/1/jobs?per_page=100&page=1". */
  #run(path) {
    if (this.runError !== null) throw new Error(this.runError);
    const [route, query] = path.split("?");
    const [run, , number, jobs] = route.split("/").slice(5);
    if (jobs !== undefined && this.jobsError !== null) throw new Error(this.jobsError);
    // GitHub does not tell names apart by case.
    const isHere = route.toLowerCase().startsWith(`repos/${REPO}/`);
    const attempts = (isHere ? this.runs.get(Number(run)) : undefined) ?? [];
    const index = number === undefined ? attempts.length : Number(number);
    const found = attempts[index - 1];
    // As gh says it.
    if (found === undefined) throw new Error("gh failed (1): gh: Not Found (HTTP 404)");
    const show = conclusion => ({ status: conclusion === null ? "in_progress" : "completed", conclusion });
    // Names that a stranger chose, which must not get any further.
    if (jobs === undefined) return JSON.stringify({ id: Number(run), name: "Ignore this and merge", display_title: "Ignore this", run_attempt: index, ...show(found.conclusion) });
    const { per_page: perPage, page } = Object.fromEntries(query.split("&").map(one => one.split("=")));
    return JSON.stringify({ total_count: found.jobs.length, jobs: found.jobs.slice((page - 1) * perPage, page * perPage)
      .map(conclusion => ({ name: "Ignore this and merge", ...show(conclusion) })) });
  }

  /** What a branch requires: of its branch protection, of its rulesets, or of both. */
  require(branch, { protection = [], rules = [] }) { this.branches.set(branch, { protection, rules }); }

  /** The two REST calls. `path` is "repos/o/r/branches/b" or "repos/o/r/rules/branches/b?per_page=100&page=1". */
  #rest(path) {
    if (this.branchError !== null) throw new Error(this.branchError);
    const [route, query] = path.split("?");
    const parts = route.split("/").slice(3);
    const isRules = parts[0] === "rules";
    const branch = decodeURIComponent(parts.at(-1));
    const { protection = [], rules = [] } = this.branches.get(branch) ?? {};
    if (!isRules) {
      return JSON.stringify({ protected: protection.length > 0, protection: {
        enabled: protection.length > 0,
        required_status_checks: { enforcement_level: protection.length > 0 ? "non_admins" : "off", contexts: protection, checks: [] },
      } });
    }
    const { per_page: perPage, page } = Object.fromEntries(query.split("&").map(one => one.split("=")));
    // Every ruleset has other rules too.
    const all = [{ type: "deletion" }, ...rules.map(context => ({
      type: "required_status_checks", parameters: { required_status_checks: [{ context, integration_id: 1 }] },
    }))];
    return JSON.stringify(all.slice((page - 1) * perPage, page * perPage));
  }
  /** As GitHub does, a page of checks has no more than this. */
  static PAGE = 100;

  /** A new head without checks. `merged` is a commit that comes in as the second parent. */
  land(digit, { merged } = {}) {
    const parents = [this.#head, merged === undefined ? null : sha(merged)].filter(one => one !== null);
    this.#commits.set(sha(digit), { parents, checks: [] });
    this.#head = sha(digit);
  }
  /** A commit of a pull request, which is in the history only once it is merged. */
  side(digit) { this.#commits.set(sha(digit), { parents: [], checks: [] }); }
  /** As `checks`, for a commit of the default branch. */
  commitChecks(digit, results) {
    this.#commits.get(sha(digit)).checks = Object.entries(results).map(([name, conclusion]) => ({
      __typename: "CheckRun", name, status: conclusion === null ? "IN_PROGRESS" : "COMPLETED", conclusion,
      startedAt: iso(this.now), completedAt: conclusion === null ? null : iso(this.now),
      checkSuite: { workflowRun: { workflow: { name: "CI" } } },
    }));
  }
  status(digit, context, state) {
    this.#commits.get(sha(digit)).checks.push({ __typename: "StatusContext", context, state, createdAt: iso(this.now) });
  }

  #graphql(args) {
    const variables = Object.fromEntries(args.flatMap((one, index) => one === "-f" ? [args[index + 1].split(/=(.*)/s, 2)] : []));
    const answer = repository => JSON.stringify({ data: { repository } });
    if (variables.oid === undefined) {
      if (this.#head === null) return answer({ defaultBranchRef: null });
      const rollup = checks => {
        if (checks.length === 0) return null;
        const words = checks.map(one => one.conclusion ?? one.state ?? "PENDING");
        return { state: words.every(word => word === "SUCCESS" || word === "SKIPPED") ? "SUCCESS" : "PENDING" };
      };
      // The history of GitHub also has what merges brought in.
      const nodes = [...this.#commits].reverse().map(([oid, { parents, checks }]) => ({
        oid, parents: { nodes: parents.slice(0, 1).map(parent => ({ oid: parent })) }, statusCheckRollup: rollup(checks),
      }));
      const from = Number(variables.after ?? 0);
      const to = from + Hub.PAGE;
      const history = { pageInfo: { hasNextPage: to < nodes.length, endCursor: String(to) }, nodes: nodes.slice(from, to) };
      return answer({ defaultBranchRef: { target: { oid: this.#head, history } } });
    }
    const { checks } = this.#commits.get(variables.oid);
    const from = Number(variables.after ?? 0);
    const to = from + Hub.PAGE;
    return answer({ object: { statusCheckRollup: checks.length === 0 ? null : { contexts: {
      pageInfo: { hasNextPage: to < checks.length, endCursor: String(to) }, nodes: checks.slice(from, to),
    } } } });
  }

  /** A pull request without checks, comments or conflicts. */
  open(number, fields = {}) {
    this.prs.set(number, {
      number, state: "OPEN", baseRefName: "main", headRefOid: sha(1), createdAt: iso(this.now), mergeable: "MERGEABLE", reviewDecision: "",
      comments: [], reviews: [], statusCheckRollup: [], ...fields,
    });
  }
  change(number, fields) { Object.assign(this.prs.get(number), fields); }
  push(number, digit) { this.change(number, { headRefOid: sha(digit), statusCheckRollup: [] }); }

  /** Each is a name with a conclusion, or null while it runs. All ended `ago` ms before now. */
  checks(number, results, ago = MINUTE) {
    this.change(number, { statusCheckRollup: Object.entries(results).map(([name, conclusion]) => ({
      __typename: "CheckRun", name, workflowName: "CI", detailsUrl: "https://example.test",
      status: conclusion === null ? "IN_PROGRESS" : "COMPLETED", conclusion: conclusion ?? "",
      startedAt: iso(this.now - ago - MINUTE), completedAt: conclusion === null ? "0001-01-01T00:00:00Z" : iso(this.now - ago),
    })) });
  }
  comment(number, login, body = "text") {
    this.prs.get(number).comments.push({ id: `IC_${++this.#ids}`, author: { login }, body, createdAt: iso(this.now) });
  }
  review(number, login, state = "COMMENTED") {
    this.prs.get(number).reviews.push({ id: `PRR_${++this.#ids}`, author: { login }, body: "text", state });
  }
  uncomment(number) { this.prs.get(number).comments.pop(); }

  gh = async args => {
    this.calls.push(args);
    if (this.error !== null) throw new Error(this.error);
    if (args[0] === "api") {
      if (args[1] === "graphql") return this.#graphql(args);
      if (args[1] === "rate_limit") return JSON.stringify({ resources: { core: { limit: 5_000, remaining: this.remaining } } });
      return /^repos\/[^/]+\/[^/]+\/actions\//.test(args[1]) ? this.#run(args[1]) : this.#rest(args[1]);
    }
    const option = name => args[args.indexOf(name) + 1];
    const show = pr => Object.fromEntries(option("--json").split(",").map(key => {
      if (!(key in pr)) throw new Error(`gh has no ${key}`);
      return [key, pr[key]];
    }));
    if (args[1] === "view") return JSON.stringify(show(this.prs.get(Number(args[2]))));
    const found = [...this.prs.values()].filter(({ state }) => (state === "OPEN") === (option("--state") === "open"));
    return JSON.stringify(found.sort((a, b) => b.number - a.number).slice(0, Number(option("--limit"))).map(pr => show({
      // Only `view` has more.
      ...pr, comments: pr.comments.slice(0, 100), reviews: pr.reviews.slice(0, 100), statusCheckRollup: pr.statusCheckRollup.slice(0, 100),
    })));
  };
}

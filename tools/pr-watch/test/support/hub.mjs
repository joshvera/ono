// GitHub as `gh` shows it: the raw JSON for each call, so the tests go through the real parser.
export const MINUTE = 60_000;
export const REPO = "joshvera/ono-sendai";
export const START = Date.parse("2026-12-24T12:00:00Z");
export const sha = digit => String(digit).repeat(40);
const iso = at => new Date(at).toISOString().replace(".000Z", "Z");

export class Hub {
  now = START;
  /** Set to make every call fail. */
  error = null;
  calls = [];
  #prs = new Map();
  #ids = 0;

  /** A pull request without checks, comments or conflicts. */
  open(number, fields = {}) {
    this.#prs.set(number, {
      number, state: "OPEN", headRefOid: sha(1), createdAt: iso(this.now), mergeable: "MERGEABLE", reviewDecision: "",
      comments: [], reviews: [], statusCheckRollup: [], ...fields,
    });
  }
  change(number, fields) { Object.assign(this.#prs.get(number), fields); }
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
    this.#prs.get(number).comments.push({ id: `IC_${++this.#ids}`, author: { login }, body, createdAt: iso(this.now) });
  }
  review(number, login, state = "COMMENTED") {
    this.#prs.get(number).reviews.push({ id: `PRR_${++this.#ids}`, author: { login }, body: "text", state });
  }
  uncomment(number) { this.#prs.get(number).comments.pop(); }

  gh = async args => {
    this.calls.push(args);
    if (this.error !== null) throw new Error(this.error);
    const option = name => args[args.indexOf(name) + 1];
    const show = pr => Object.fromEntries(option("--json").split(",").map(key => {
      if (!(key in pr)) throw new Error(`gh has no ${key}`);
      return [key, pr[key]];
    }));
    if (args[1] === "view") return JSON.stringify(show(this.#prs.get(Number(args[2]))));
    const found = [...this.#prs.values()].filter(({ state }) => (state === "OPEN") === (option("--state") === "open"));
    return JSON.stringify(found.sort((a, b) => b.number - a.number).slice(0, Number(option("--limit"))).map(pr => show({
      // Only `view` has more.
      ...pr, comments: pr.comments.slice(0, 100), reviews: pr.reviews.slice(0, 100), statusCheckRollup: pr.statusCheckRollup.slice(0, 100),
    })));
  };
}

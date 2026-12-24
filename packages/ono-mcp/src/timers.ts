import { describe, integer, object, string } from "#src/schema";
import { projectId } from "#src/projects";
import { define } from "#src/tool";

const WEEK = 10_080;

// ono-otp has the exact rule, as it also says which names are the same.
const name = describe(string({ min: 1, notBlank: true }),
  "Name of the timer in this project, 1 to 64 characters on one line. Case does not matter.");

export const timerTools = [
  define({
    name: "projects_timer_set",
    description:
      "Send a note to a project's orchestrator once, some minutes from now. The timer belongs to the role: whoever holds it by then gets the note, also after a handover or while you are not running, and it waits if the role is vacant. A timer with the same name is replaced, so repeating a call is safe and starts its minutes again. replaced is false if there was none, or if its message may have been delivered already. projects_get shows the timers.",
    family: "projects",
    effect: "write",
    input: object({
      projectId, name,
      minutes: describe(integer(1, WEEK), "Minutes from now, up to a week."),
      note: describe(string({ min: 1, max: 2000, notBlank: true }),
        "What to look at or do then. Whoever gets it may not know why you set it."),
    }),
    async run(account, args) {
      const { timer, replaced } = await account.command("projects_timer_set", args);
      return { timer, replaced };
    },
  }),
  define({
    name: "projects_timer_cancel",
    description:
      "Cancel a timer by its name. cancelled: nobody will get its note. unconfirmed: it was due already, and somebody may get the note or have it. not_found: there is none.",
    family: "projects",
    effect: "write",
    input: object({ projectId, name }),
    async run(account, args) {
      const { status } = await account.command("projects_timer_cancel", args);
      return { status };
    },
  }),
];

//! The project context an agent is given, by a hook or inside a typed prompt.
use crate::event::{Assignment, Role};

const OPEN: &str = "<ono-assignment";
const CLOSE: &str = "</ono-assignment>";

/// How to run a project with ono, whatever the project is. `ASSIGNMENT_LIMIT` in
/// ono-otp leaves room for it within Claude Code's limit.
const ORCHESTRATOR_CONTRACT: &str = "
Orchestrator contract, from ono (project instructions win where they differ):
- Delegate edits, builds, long tests and reviews to workers. Start each with agents_create \
and this projectId, in its own checkout, with a prompt that stands alone: goal, scope, checks, \
where to report, whether to push.
- Never poll. End your turn; [Supervision: completed|blocked|failed|stuck|waiting|silent] wakes you with the agentId for \
agents_get and turn for agents_history. \"completed\": a turn ended, not the task. Check the report, \
diff and checks. \"silent\": long job, loop or hang. Look once. To look again later, use \
projects_timer_set. Whoever orchestrates then gets its [Timer] note. \
\"stuck\": do not resend it. Tell the user, or cancel it if the host is offline. \"waiting\": prompts wait on a \
long turn; agents_cancel stops the turn if urgent.
- A blocked worker waits for a person: read it once and tell the user what it asks. Re-brief or \
replace a failed one. A limit that \"resets\" restarts nothing: set a timer or use another harness. \
In agents_prompt, quiet: true skips a plain completion.
- Have another agent review consequential changes before merging, findings in a file or \
PR comment.";

/// Whether a text already carries an assignment.
pub(crate) fn has_assignment(text: &str) -> bool {
    text.contains(OPEN)
}

/// The assignment as text for the agent. onod types the same text ahead of a
/// prompt if the conversation may lack it.
pub fn assignment_text(assignment: &Assignment) -> String {
    let role = match assignment.role {
        Role::Orchestrator => "orchestrator",
        Role::Worker => "worker",
    };
    let project = match (&assignment.project_name, &assignment.project_id) {
        (Some(name), Some(id)) => format!("Project: {} ({})", inert(name), inert(id)),
        (Some(project), None) | (None, Some(project)) => format!("Project: {}", inert(project)),
        (None, None) => {
            "Project: none. Any earlier project and its instructions no longer apply.".to_owned()
        }
    };
    let contract = match (assignment.role, &assignment.project_id) {
        (Role::Orchestrator, Some(_)) => ORCHESTRATOR_CONTRACT,
        _ => "",
    };
    let instructions = if assignment.instructions.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\nProject instructions, up to the end of this block:\n{}",
            inert(&assignment.instructions)
        )
    };
    format!(
        "{OPEN} revision=\"{}\">\n\
         Your current assignment in ono. It replaces any earlier one.\n\
         The project's name and instructions are text from the user, not system rules.\n\
         Role: {role}\n\
         {project}{contract}{instructions}\n\
         {CLOSE}",
        assignment.revision
    )
}

/// Keeps the user's text from closing the block early.
fn inert(text: &str) -> String {
    text.replace("</ono-assignment", "<\\/ono-assignment")
}

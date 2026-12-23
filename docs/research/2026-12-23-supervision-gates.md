# RFD 0002 pre-implementation checks

The delivery check matched 15 expectations. In busy_closes_without_a_receipt
(50 states), repeat the command before learning Busy, accept Busy, type the
delayed copy when the tab frees, and type a new attempt when it frees again.
The daemon remembers typed attempts only. Keep the ID, freeze the message
and retain quiet doubt even on untyped Busy.

Private homes, loopback model streaming scripted calls and a stdio MCP server.
No Rex or remote model. Pi's installed launcher points into the excluded global
directory, so the Pi run used a private npm copy of the research version.
The answers used ASCII padding plus a final record. All receipt allowlists stay empty.

* Claude Code 2.1.357. PostToolUse had agent_id and agent_type for a
  general-purpose child only. At 10 and 39,000 bytes of padding both hook
  and request had the line. At 41,000, 99,000, 101,000 and 490,000 neither
  did (also absent at 490,000 with MAX_MCP_OUTPUT_TOKENS=256).
  SIGINT while the hook waited after recording the short result, then
  --continue, left no record in the next request.
* Pi 1.10.0. Both inner and outer tool_result fired. The outer codemode
  result and model retained the line at all six sizes and at 490,000 with
  max_output_tokens=256. Returning the token or a prefix removed the full
  line, and appending text changed it. The inner event still had it.
  SIGINT after capture in the extension then -c omitted it. No verified
  parent/child discriminator.
* Codex CLI 0.179.0. Trusted temporary project, local MCP tool approved,
  PostToolUse in hooks.json with no additional hook approval (the installer
  preserves positions and grants no trust). No hook output even on successful
  calls. The request contained the marker at 10, 11,900, 12,100, 39,000,
  41,000 and 490,000 bytes and at 490,000 with tool_output_token_limit=256.
  No hook means no subagent, byte equality or interruption guarantee.

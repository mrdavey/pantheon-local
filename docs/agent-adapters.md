# Add an agent adapter

A custom executable is the shortest way to connect another coding agent. Register it in the state directory’s `profiles.json` under a unique profile name. The executable must be runnable by the local user.

```json
{"profiles":{"my-agent":{"kind":"custom","executable":"/absolute/path/to/my-adapter"}}}
```

1. Implement `--version` and `turn-v1`. Read one JSON request from standard input and write newline-delimited JSON to standard output. See the [request, events, and result examples](architecture.md#native-adapters) and [fixture agent](../examples/fixture-agent/main.rs).
2. Use the supplied working directory and role. Pass the prompt to the native harness with its normal account, skill discovery, and permissions. Return a session identifier when the harness supports resuming. Give workers edit access to their assigned checkout. A worker reports the commit it created, or returns `ready` with exact reviewed file paths and a validation summary when its sandbox protects Git. For an evidence-only assignment, return `verified` with the checked HEAD and the commands and observed results. The checkout must be clean at its assigned base. For a merge repair, resolve and name every conflicted file. Pantheon records the two-parent commit.
3. Stream public progress events and emit one final result. Report provider errors and handle cancellation of the process group. Include token and cost fields only when the provider supplies reliable measurements. Document which model settings and delegation controls the harness supports.
4. Open **Agent setup**, choose **Check again**, and exercise the roles you support in a disposable project. Cover normal completion, missing credentials, failure, cancellation, and resume with deterministic fixtures. Keep optional native account tests separate.

To report native subagents in **Agents**, give each child a stable ID within the turn. Announce its parent before sending its output. Use `parent_agent` for a nested child and omit it for a direct child. Send another `subagent` event to update state or provide a result in `text`. Include the same `agent` ID on that child's ordinary output, usage and reasoning-summary events.

```json
{"event":{"type":"subagent","agent":"review","title":"Review export","state":"running"}}
{"event":{"type":"stdout","agent":"review","text":"Checked the CSV header."}}
{"event":{"type":"reasoning_summary","agent":"review","text":"Compare the header with the export contract."}}
{"event":{"type":"usage","agent":"review","reasoning_tokens":32}}
{"event":{"type":"subagent","agent":"review","state":"received","text":"Header matches the contract."}}
```

Use `reasoning_tokens` only when the harness reports a cumulative count for the current turn. A child may report a result without streaming its transcript.

## Model checks

Antigravity and Hermes model suggestions come from a fresh ACP session. Startup checks the selected model and the effort choices available after selecting it, without submitting a prompt. Pantheon converts supported combined Antigravity IDs into model and effort. If a choice disappears, the run uses the harness default and records the change in coordinator chat. Codex checks explicit overrides against its live catalog when available. Claude provides local settings and sign-in status. A successful preflight cannot establish remote quota or guarantee provider authorization for inference.

When resuming an ACP session, Pantheon treats updates during `session/load` as history. The last reported cost establishes the new turn’s baseline. A child that becomes active again keeps its recorded ancestry. Historical replies and child output stay with their original turn.

## Agent mail

Worker questions, findings and coordinator replies are recorded with sender and recipient. Pantheon includes queued mail in an eligible turn's prompt. Any mail-enabled role can include `read_ids` for messages it explicitly read. A worker can also include `messages` for addressed exchanges at handoff. A message entry has an `id`, `text` and either `to` with recipient addresses or `reply_to` with the original message ID. A worker reporting completion after a required decision also returns the `reviewed_decisions` revision from its prompt. If more decisions are pending, Pantheon resumes the same checkout with the next batch.

Live messaging is enabled by default for Codex CLI 0.172.0 and later stable versions. A fresh Codex thread registers mailbox tools through App Server. A resumed thread uses live tools when a previous supervised turn registered them. Older threads receive messages at turn boundaries. Set `SWARM_CODEX_LIVE_MAIL=0` when starting the daemon to use turn-boundary delivery. An explicit `SWARM_CODEX_LIVE_MAIL=1` enables live messaging for testing a CLI outside the default version range.

The tools can send, reply, check pending messages, and acknowledge exact message IDs. A worker waiting on an essential reply registers the wait and ends with `{"status":"waiting","message":"what is missing"}`. The scheduler resumes it in the same checkout. Pausing, restarting or revising the checks preserves the wait. A matching reply or operator answer releases it. A new round closes outstanding deliveries from the previous round. Native child messages may be routed through the parent, whose receipt is recorded separately. [Native test commands](../CONTRIBUTING.md)

Run `cargo test --locked --test native native_mailbox -- --ignored --nocapture` to qualify live messaging in a disposable project with a signed-in Codex CLI.

For a built-in adapter, wire the harness into [profile validation and process dispatch](../src/adapter.rs), [model discovery](../src/adapter/models.rs), the compatibility checks, and [Agent setup](../web/src/setup.jsx). Add its installation and account instructions, supported platforms, and an [example profile](../examples/profiles.json). Update the CI target dependencies when the integration introduces new build or test inputs. Run the [contributor checks](../CONTRIBUTING.md).

## Request an integration

In **Agent setup → Set up an agent**, choose **Request support for another agent** to open the [GitHub issue form](https://github.com/mrdavey/pantheon-local/issues/new?template=agent_integration.yml). Enter the agent name and what you would use it for. A link to its website or docs is optional.

## Submit an adapter

Push the implementation to a branch or fork and open a pull request using the [adapter PR template](../.github/PULL_REQUEST_TEMPLATE/agent_adapter.md). Link the request issue if there is one. To open the PR form directly, substitute your fork owner and branch in `https://github.com/mrdavey/pantheon-local/compare/main...OWNER:BRANCH?quick_pull=1&template=agent_adapter.md`.

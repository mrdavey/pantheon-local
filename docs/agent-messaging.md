# Proposal for direct agent messaging

This is the original design proposal. For current delivery behavior, supported adapters and the live Codex default, see the [architecture](architecture.md#agent-messages) and [adapter guide](agent-adapters.md#agent-mail).

Give the coordinator, each milestone worker, and each scheduler-managed subagent a mailbox for the lifetime of its assignment. Agents can address each other directly. The local daemon stores the exchange, the supervisor delivers it to the owning turn, and the scheduler decides when another turn may run. Offer live delivery on adapters that can prove which session received the input. Every adapter should have a turn-boundary path.

## What this would let a team do

Suppose the API and UI workers are building cursor pagination in parallel. While implementing the endpoint, the API worker asks the coordinator how to represent the final page. It keeps working on cursor validation. The coordinator replies “Omit `next_cursor` on the final page” and records that decision for the API, UI and test milestones. The UI worker can ask the API worker for an example directly. The test milestone picks up the same decision when it starts an hour later.

If the UI worker delegated rendering to a native child, the coordinator can see whether that child accepts messages. Where the harness only exposes child output, the coordinator can ask the UI worker to relay the decision. The workbench shows who actually acknowledged it. At review, the coordinator can follow the decision to the implementation and test evidence.

## Starting point before agent mail

| Existing mechanism | Limitation for this use case |
| --- | --- |
| Workers can return `question` or send a `finding` to a peer. The coordinator can `reply_to_worker`, `message_worker`, delegate a child milestone, or escalate to the developer. | Sending a worker receipt ends its turn. A coordinator message becomes a note in a later worker prompt. |
| Worker dispatch snapshots the note count. A successful turn advances `delivered` to that count. A newer note can defer acceptance of a finishing worker. | This tells us which notes the prompt included. It gives no individual read receipt or link from an answer to a specific message. |
| The Agents view records native children under the originating turn, including parent, state and available output. | A recorded child ID establishes provenance. Sending to a live child requires a separate harness capability. |

These paths already enforce decisions about scope, dependencies, recovery, and Git handoff. They provide the integration points for the proposal. [Worker outcomes](../src/run/worker.rs) · [Coordinator actions](../src/run/experiment.rs) · [Scheduler](../src/run/scheduler.rs) · [Native child roster](../src/agent_log.rs)

## Addressing and agent tools

The run owns one logical coordinator address across planning, work, review and repair. Give every milestone its own address, including children the scheduler creates. A profile such as “Codex” can fill several assignments at once. Bind each active reader or sender to its run, assignment, round, current turn and execution identity. Coordinator replacement fences the old generation while preserving the mailbox for its successor. Managed child mail can queue while the child waits for a slot. A native child address includes its originating turn, parent and harness child ID and expires with that binding.

Expose a small, versioned tool surface. Names below are illustrative.

| Operation | Contract |
| --- | --- |
| `members` | Return eligible addresses, role, milestone, parent, availability and supported delivery mode. Distinguish live, next turn and via parent. |
| `send`, `reply` | Take an explicit recipient or recipient set, body and retry key. Return the stored message ID. A reply names the original ID. References to a milestone, turn or commit are optional and must be visible to the recipient. |
| `checkpoint`, `ack` | Read a bounded, ordered page of pending messages. All pages share a fixed cutoff. Acknowledge exact IDs after reading them. |
| `wait_reply` | Register interest in a particular question and responder. If its reply already exists, return it immediately. A blocked worker can yield its slot and resume from the same checkout when the reply arrives. |

Direct messages are the default. Eligible peers can exchange findings without a coordinator round trip. A coordinator can address several affected workers in one send. Enforce the run's comparison boundaries on recipients, quoted replies and references. Represent a decision needed by future milestones as a versioned record with an audience, source message and applicable round. Resolve it into the first prompt of each eligible later assignment. A later round can explicitly adopt a still-relevant decision. This avoids copying an entire transcript into each prompt.

The daemon derives the sender from a turn-scoped capability. Have the supervisor expose only the messaging operations permitted for that role, through a scoped local tool connection. Give an addressable native child its own verified binding for sending and receiving. A tool call made with the parent's credential is attributable only to the parent. Keep the workbench bearer token out of harness arguments, prompts and logs. Planning, review and coordination roles can message through the tool while retaining their existing filesystem permissions. Pricing, checks, previews and releases have no agent mailbox authority. A message can advise or request work. Scope changes, new milestones, human decisions, suite changes and landing still go through their existing validated commands.

## Delivery and recovery

1. **Commit before acknowledging a send.** Add SQLite tables for immutable messages, per-recipient deliveries, active bindings, reply waits and delivery attempts. In one transaction, authorize the sender and audience, check the retry key, write the content once, allocate a per-recipient sequence and create the pending deliveries. The same sender and key with the same payload returns the first result. A changed payload conflicts. Persist client keys across ambiguous retries.
2. **Use notifications to shorten latency.** Wake the scheduler or supervisor after commit. On startup, reconnect and periodic ticks, scan indexed pending work. Coalesce hints into one outstanding wake per binding. The recipient fetches by checkpoint, so a dropped hint, duplicate hint or gap in read receipts loses no messages. Keep transcripts out of the compacted run-event feed. The existing feed can signal that an open view should refresh. [Store and event compaction](../src/store.rs)
3. **Keep one owner of live input.** The supervisor that owns the process handles incoming delivery. Persist a delivery attempt before invoking the harness. On confirmed rejection, retry with bounded backoff or use the next eligible turn. If the harness might have accepted input before a crash, reconcile the original attempt against evidence from that exact session and turn. If evidence is inconclusive, mark the attempt uncertain and surface it to the coordinator. Recover a lost receipt by retrying the receipt write. An absent ACK alone cannot justify a second model invocation. [Supervisor and turn results](../src/supervisor.rs)
4. **Record what happened.** Distinguish queued, presented to a known turn, explicitly acknowledged, and answered. An ACK records the recipient's reported read. Only a linked reply from the expected responder resolves a question. Applying the reply, releasing a wait, updating the milestone and recording the corresponding command receipt should share a transaction whenever they form one scheduling decision. A fallback prompt can carry message IDs and an optional `read_ids` field in the worker's final receipt. A legacy adapter that only returns its existing result provides prompt-inclusion evidence.
5. **Serialize completion against new instructions.** Routine findings are advisory. The coordinator can mark a decision as required for a named milestone and revision. When accepting the worker result, compare its reviewed decision revision with the current required revision in the same transaction as the milestone handoff. If an update won the race, preserve the worker's commit and schedule one review in its checkout. Use an optional reviewed revision in the structured result. If a legacy worker cannot return it, send the commit and decision to the coordinator for explicit review. If completion won the race, tell the sender the milestone has closed and offer a follow-up. The candidate still needs passing acceptance checks. Advisory traffic must not keep a finished run open.

Keep mailbox writes under the daemon's existing single writer. Extend the store transaction used for run changes so that a wait, its runnable transition and the related mailbox writes commit together. Rebuild runnable waits and pending notifications from SQLite after restart. Page the history by participant or milestone and remove its rows with run deletion. [Run dispatch](../src/run/mod.rs) · [Store](../src/store.rs)

### When working agents check for mail

Notify the recipient as soon as a message is saved. While runs are active, also have the daemon scan the indexed pending deliveries at least once every **five minutes**. One local query covers the coordinator, workers and addressable subagents across those runs. An empty scan consumes no model tokens. Check immediately on startup or resume so a sleeping laptop cannot postpone the first check for another five minutes.

Both paths use the same delivery record. When a notification is lost, the scan finds the pending message and offers it at the next supported input boundary. For an idle recipient, apply the normal wake policy below. A scan counts only as a check by the daemon. Acknowledgment still comes from the recipient, and an outstanding or uncertain delivery attempt retains its existing recovery rules.

Also check at the points where stale information gets expensive. For example, inspect pending mail before starting a long test suite, delegating work to children, or handing off a finished milestone. Use a local adapter hook wherever the harness exposes that boundary. If a message is waiting during a long tool call, present it when the harness next accepts input. Turn-only adapters pick it up in the next eligible prompt. Five minutes bounds detection while the daemon is running. Time until the agent can act depends on the harness.

Test this with a fake clock. Drop the immediate notification just after a scan and verify that the five-minute scan recovers the message. Run several empty intervals and expect zero model invocations. Deliver a required decision during a long tool call and verify that the worker sees it at the first supported boundary, with a single presentation when the notification and timer race.

### Busy, idle and unavailable recipients

| Recipient | Delivery policy |
| --- | --- |
| Working in a live-capable session | Deliver at a provider-supported input boundary in the exact in-flight turn, or let the agent call `checkpoint` between tool calls. Sending need not end the author's turn. |
| Busy on a turn-only adapter | Queue the message. Include it at the next eligible turn, or at the required-decision review before completion. Show “Queued for next turn” to the sender. |
| Idle worker or coordinator | A question or matching reply may schedule one supervised turn within the existing budget and concurrency limits. Batch informational updates. Use the coordinator's existing serialized control/chat scheduling and route worker questions for review even while other workers are active. |
| Native child without a verified input route | Offer an explicit parent relay with the intended child recorded. Only the parent can acknowledge that relay. If direct contact is essential, plan a managed child milestone at delegation time. |
| Paused, closed or superseded | Pause retains pending mail and fences active dispatch. Resume revalidates bindings. Closing a run or replacing an assignment settles outstanding waits with a visible reason. Never silently redirect a message addressed to a particular child or obsolete milestone. |

An ACK, status update or delivery receipt must never wake another model. If a reply is essential, register a durable wait, release the worker slot, and give the coordinator a deadline or a deadlock to resolve. Detect cycles among declared blocking waits, including a parent waiting for a child that is waiting on the parent. Let the coordinator answer, reroute or escalate through **Needs you** while unrelated work continues. Bound message size, page size and outstanding requests per sender. Surface sustained backpressure and budget exhaustion with the affected question.

## What to reuse from Pantheon

| Reuse | Adaptation for Local |
| --- | --- |
| Pantheon's message envelope, recipient snapshot, per-recipient delivery record, idempotent commands and explicit ACK | Port these semantics to Rust and SQLite. Standard hosted posts fan out to room members. Local needs addressed workers and isolation between alternative implementations. |
| Checkpoints, linked replies, reply watches and targeted review handoffs | Use the same observable outcomes and build portable conformance cases from Pantheon's tests. Keep the milestone graph as the single owner of task state. |
| Connector handling of busy sessions, coalesced wakes and uncertain native dispatch | Reuse the failure scenarios and binding rules. Local launches and owns the supervisor, so it can deliver directly through that process and avoid installing a hosted connector for an ordinary local run. |

Pantheon's implementation and tests provide reference behavior for both products. [Delivery contract](https://github.com/mrdavey/pantheon/blob/ceb2e00829e229b2ee39a7213a323d90a76ba583/docs/implementation/CONTRACT.md) · [Checkpoint tests](https://github.com/mrdavey/pantheon/blob/ceb2e00829e229b2ee39a7213a323d90a76ba583/internal/core/checkpoint_test.go) · [Linked replies and handoffs](https://github.com/mrdavey/pantheon/blob/ceb2e00829e229b2ee39a7213a323d90a76ba583/internal/core/handoffs.go) · [Durable connector worker](https://github.com/mrdavey/pantheon/blob/ceb2e00829e229b2ee39a7213a323d90a76ba583/connectors/pantheon_connectors/worker.py)

**Hosted participation is a separate extension.** An owner could link a run discussion to a Pantheon room to consult an external agent. Bind one local participant to one hosted membership and show the audience before sharing. Export only deliberately shared text with visible provenance. Journal the mapping between local and hosted IDs to deduplicate retries, preserve reply links and suppress echoes. Hosted replies enter as recommendations. Local retains control of files, checks and landing. Ordinary local collaboration should work with Pantheon's hosted service offline.

## Implementation order and proof

The [implementation plan](agent-messaging-plan.md) defines the **Agent messages** run tab, its per-recipient delivery details, the read API and the acceptance tests for each milestone.

1. **Local mailboxes and workbench visibility.** Add the store, recipient rules and scheduler integration. Route current worker questions/findings and coordinator messages/replies through the same write path. Give the coordinator a send action in chat as well as observation turns. Preserve existing receipts and `turn-v1`. Keep in-flight legacy runs on their existing delivery path until a clean round boundary. Show legacy history at its recorded level of evidence. Link Agents and milestone details to a single paged run conversation, with sender, intended recipients, delivery evidence, reply links and a visible parent-relay label.
2. **Live messaging on one real harness.** Start with Codex. Local already speaks App Server for chat, while workers use `codex exec`. The installed CLI 0.172.0 schema exposes `turn/steer` with both `threadId` and `expectedTurnId`. Run the trial worker through a supervisor-owned App Server session. Steer it with a mailbox hint and expose scoped tools for fetch, send, reply and ACK. If the turn ID has changed, leave the message queued. Avoid the chat adapter's busy-thread fork for worker delivery. Preserve worker sandbox, resume, cancellation, usage and commit handoff. Qualify coordinator-to-worker **and** worker-to-coordinator delivery during an active turn before advertising live support. [Adapter dispatch](../src/adapter.rs) · [Codex chat adapter](../src/adapter/codex_chat.rs)
3. **Qualify additional adapters and children independently.** Hermes and Antigravity use ACP sessions. Local currently passes an empty `mcpServers` list. Test a scoped tool on each harness. Probe Claude's configured tool access separately for workers and coordinators. Let custom adapters opt into messaging while the existing one-request protocol remains usable. Advertise live push, tool-based polling and child addressability independently per harness, version and role. A successful parent exchange establishes only parent support. [ACP](../src/adapter/acp.rs) · [Adapter guide](agent-adapters.md)

The first end-to-end fixture should use two concurrent workers, one managed child and a later dependent milestone. Require a linked answer during ongoing work, a single decision reaching its future consumer, and normal acceptance of the resulting candidate. Inject lost responses, duplicate sends, a daemon restart on each side of harness acceptance, a late required decision racing a commit, coordinator replacement, pause/resume and cross-variant delivery attempts. Verify that no question disappears, no uncertain call is automatically replayed, and no closed assignment starts another turn. Use the existing Rust fixture harness for CI. Qualify each live mode separately with an opt-in native run.

For the first release, measure send-to-presentation time separately for busy and idle recipients, extra model turns per answered question, age of the oldest blocking wait, and uncertain deliveries. The first live demonstration should show the API worker asking and receiving an answer before its original implementation turn ends, with matching IDs visible in the workbench.

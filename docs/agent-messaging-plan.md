# Implementation plan for agent messaging

This plan records the design and qualification milestones. The [architecture](architecture.md#agent-messages) describes shipped behavior and the [adapter guide](agent-adapters.md#agent-mail) lists live delivery settings.

Ship a run-level **Agent messages** tab alongside **Coordinator chat**. It gives the operator one chronological view of conversations among the coordinator, workers and subagents, across all milestones. Agents continue to receive only the messages addressed to them. The operator can inspect the feed without joining a conversation, waking an agent or marking its mail as read. Use Coordinator chat when the operator wants to give direction. [Messaging design and delivery guarantees](agent-messaging.md)

## What the operator sees

Open a run and select **Agent messages**. Show the latest page in chronological order. Every row has the sender's name and assignment, the intended recipient or recipient group, the time, the message and the available delivery evidence. Use names such as “API worker” and “UI worker” even if both use the same Codex profile. For a child, include the parent assignment in its identity. Keep the names and roles from the time of the exchange so a coordinator change cannot relabel history.

In this pagination exchange, the operator has opened **Delivery details** on the coordinator's reply.

```text
10:31  API worker → Coordinator
       What should the endpoint return on the final page?
       1 reply

10:32  Coordinator → API worker, UI worker, Test worker
       Omit next_cursor on the final page.
       In reply to the API worker · Pagination

       API worker    Acknowledged at 10:32
       UI worker     Presented at 10:33
       Test worker   Queued for next turn
```

The **To** line gives the intended audience, including queued recipients. For a long list, show the first two names and an accessible “+N” button. **Delivery details** lists everyone by name, latest evidence and timestamp when known. “Presented” requires evidence tied to that recipient's session. “Acknowledged” requires an explicit read receipt. Show “Delivery uncertain” when acceptance is ambiguous and “Included in prompt” for legacy prompt evidence. A parent relay reads “Via UI worker” and credits the parent with its receipt. A reply links to the original message and identifies its author separately from delivery status. A future milestone that first learns a decision from its starting context gets a linked delivery entry when assigned. Preserve the original send-time audience.

Selecting a reply count or an **In reply to** link opens the original message and its replies. On desktop, show the thread beside the timeline. On mobile, use a full-width detail view with Back. Provide filters for participant (sent or addressed to), milestone and round. A **View messages** link on an agent or milestone opens the same timeline with that filter applied. When viewing older messages, retain the scroll position and offer **New messages**. An acknowledgment updates the existing row in place.

Adapt Pantheon's author labels, message links and recipient receipt control to Local's shared Markdown, disclosure and theme components. Slack's thread view is a reference for keeping related replies together. Signal's message details informed the choice to put individual delivery times behind one tap. [Pantheon history and receipts](https://github.com/mrdavey/pantheon/blob/ceb2e00829e229b2ee39a7213a323d90a76ba583/web/src/dispatch/HistoryView.tsx) · [Slack threads](https://slack.com/help/articles/115000769927-Use-threads-to-organize-discussions) · [Signal message details](https://support.signal.org/hc/en-us/articles/360054649071-View-Message-Details)

## Delivery milestones

| Milestone | Depends on | Ready when |
| --- | --- | --- |
| 1. Durable messages and receipts | Existing run store | A retried send creates one message and one delivery per intended recipient, including across restart. |
| 2. Record real exchanges and expose the history | 1 | A worker question, coordinator reply and peer finding appear through the read API with their original identities and evidence. |
| 3. Ship the group-chat viewer | 2 for integration | An operator can identify who sent, received and acknowledged a message, open the reply, and return to the same place on desktop and mobile. |
| 4. Deliver pending mail and recover missed notifications | 1 and 2 | The five-minute backup scan recovers a lost notification. An empty inbox consumes zero model turns. |
| 5. Qualify live delivery and subagent routes | 3 and 4 for acceptance | A live worker asks and receives an answer during the same turn. The UI shows the real delivery route and evidence. |

Start the UI against a fixture as soon as the read contract in milestone 2 is agreed. Milestones 3 and 4 can then proceed in parallel. The first usable release is the viewer backed by actual turn-boundary exchanges. Live steering, additional harnesses and a future hosted-room bridge can ship independently.

### 1. Add the mailbox to the Rust daemon

- Migrate SQLite to store immutable message content, sender and recipient identity snapshots, delivery attempts, receipts, reply links and waits. Keep a run-scoped message sequence for history and a change revision that advances for both new messages and updated receipts. Index by run and sequence, participant, milestone, pending state and reply parent.
- Use the existing single writer. Commit the message, recipient rows and any resulting run-state change atomically. Scope retry keys to the authenticated sender. Reject a retry with different content. Validate the run, round, variant and active binding before allowing sends or reads by an agent. Add cleanup to run deletion.
- Test concurrent retries, same-profile workers, generation changes, mixed recipient states, child IDs reused in different turns, and run deletion. The database upgrade must preserve readable historical runs. [Store](../src/store.rs) · [Run boundaries](../src/run/mod.rs)

### 2. Connect agent actions and define the operator read API

- Route worker questions and peer findings, coordinator replies and directed notes through the mailbox writer. Preserve scheduling decisions, validated commands and existing worker result formats. Link a reply using the original message ID. Start recording at a known round boundary for in-flight legacy runs. Where historical receipts cannot establish sender, audience or delivery, show the evidence available and label the gap. Opening old runs must never enqueue historical mail.
- Expose authenticated, read-only endpoints under `/api/runs/{run}/messages`. The collection returns bounded pages, an opaque cursor and the current change revision. Support participant, milestone and round filters. A message-ID lookup returns the body, sender, intended recipients, delivery evidence, relay route and authorized source references. A thread lookup returns the root and paged replies. List rows include recipient summaries and reply counts so opening the tab takes one request.
- Page by immutable message sequence and a fixed upper bound. Use the run event feed to invalidate an open view. After a change, refresh the live page and visible receipts by ID, including an older open thread. On reconnect, compare revisions and refetch what is on screen. Store transcript content in the mailbox tables because Local prunes superseded run events. Keep the operator history endpoint separate from agent checkpoint and ACK operations.
- Add Rust service fixtures for new arrivals during pagination, an ACK changing an older visible row, filtered threads, cross-run IDs, legacy history and a reader reloading repeatedly. Reading must have zero effects on delivery, scheduling and model usage. [Worker outcomes](../src/run/worker.rs) · [Coordinator actions](../src/run/experiment.rs) · [HTTP API](../src/service.rs)

### 3. Add the Agent messages tab

- Register `tab=messages` in the run navigation. Use `message` for the focused message and the shared route helper for participant, milestone and round filters. Loading a deep link fetches the message directly, even if its root is outside the current page. Preserve the selection on refresh, Back and Forward. Keep the floating Coordinator chat available for operator input.
- Build one timeline and message-details component. Reuse Local's safe Markdown renderer, filter chips, dialog, disclosure, top loading indicator and theme tokens. Link from the Agents roster and the shared milestone details used by the table, map and board. Resolve roster selections to stable mailbox identities, including disambiguation when a single profile owns several assignments.
- Support initial loading, a run with no messages, filters with no matches, a missing message, partial legacy evidence, reconnecting, and retry after a failed read. Preserve loaded content on refresh errors. Provide named buttons, keyboard operation, visible focus, return focus on close and touch-accessible recipient details. Announce new-message counts without having a screen reader reread the transcript. Respect reduced motion.
- Exercise the shared view in real desktop and mobile browsers. Cover partial delivery to three recipients, parent relays, long text and names, replies outside the current page, navigating from a milestone, reconnect, and new arrivals while scrolled back. Verify an operator opening **Delivery details** cannot create an agent ACK. [Run views](../web/src/main.jsx) · [Navigation](../web/src/navigation.js) · [Coordinator chat](../web/src/conversation.jsx) · [Agents](../web/src/run-agents.jsx) · [Milestone details](../web/src/milestones.jsx)

### 4. Deliver mail at safe work boundaries

- Notify after commit. Run one indexed scan across active runs at least every five minutes, plus checks on startup and resume. Check before expensive tools, delegation and handoff where the adapter exposes that boundary. Send through the same supervisor-owned path for both the notification and the timer. Coalesce pending notifications per binding.
- Offer pending mail in the next eligible prompt for turn-only adapters. Register a blocking wait atomically and release the worker slot. Match only a reply to the requested message from the expected responder. Preserve budget, pause, cancellation and child concurrency controls. On resume, reconcile uncertain attempts against the original session before another dispatch.
- Persist coordinator decisions that apply to future assignments. Compare required decision revisions when accepting a worker's result. If a required change arrived during completion, retain the commit and schedule its review. Routine messages can remain visible after work finishes.
- Use a fake clock and the supervised fixture harness. Drop a notification, race it against the timer, restart on either side of native acceptance, and inject a decision during a long tool call. Verify one delivery attempt where appropriate, no automatic replay of an uncertain attempt, and zero model invocations for empty scans. [Scheduler](../src/run/scheduler.rs) · [Supervisor](../src/supervisor.rs)

### 5. Prove live exchange on one harness, then extend coverage

- Trial Codex workers through supervisor-owned App Server sessions. Bind steering to the exact thread and turn. Expose scoped membership, send, reply, checkpoint, ACK and wait tools. Exercise coordinator-to-worker, worker-to-coordinator and peer-to-peer exchange while preserving cancellation, usage accounting and the Git handoff.
- Give managed child milestones normal mailbox identities. For native children, qualify sending and receiving against the exact parent and child session. If the harness offers only parent delivery, record the intended child and actual parent recipient separately. Qualify ACP, Claude and custom adapters per capability with the existing turn-boundary fallback.
- Run a complete job with an API worker, UI worker, child reviewer and a later test milestone. Drop a wake, restart the daemon, and finish the candidate under the normal checks. The operator must be able to trace the question, coordinator decision, individual receipts, parent relay and later worker's acknowledgment from one view. Keep signed-in tests opt-in and run deterministic fixtures in CI. [Adapter guide](agent-adapters.md) · [Native qualification](../tests/native.rs)

## Release checks

Use the repository's Rust tests, formatting, Clippy, frontend build and daemon-backed browser suite. Extend CI selection for any new source or test inputs. Before enabling live delivery for a harness, record an observed two-way exchange in the exact active session. Check message-to-presentation latency, age of outstanding required decisions and extra model turns per answered question. The UI can ship with queued or turn-boundary delivery evidence while live qualification proceeds. Update the architecture, adapter guide and workbench usage docs as each milestone lands. [Contributor commands](../CONTRIBUTING.md)

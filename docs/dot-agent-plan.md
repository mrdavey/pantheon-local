# Implementation plan for a Dot agent in Pantheon Local

Proposed December 3, 2026. A developer pairs their Dot once with a Pantheon Local installation and can select the same profile as coordinator, worker, or both. Each assignment carries its own role, session, working directory, and expected result. The Local daemon remains responsible for scheduling, accepting results, checking Git evidence, and landing. The first release target is a private integration on one connected Mac.

## What to build

| Component | Responsibility |
| --- | --- |
| Local adapter and daemon | Translate supervised agent turns to durable assignments. Persist each assignment before delivery, process results through existing callers, and reconcile on startup, pause, or coordinator change. Keep the workbench API on loopback. |
| Remote MCP relay | Accept outbound authenticated connections from paired daemons. Store pending assignments, event deliveries, and submitted results until acknowledged or expired. Implement the native Events subscription lifecycle. Proposed hosting is Cloud Run with Firestore transactions and a durable delivery queue. |
| Pantheon Local plugin | Own a separate plugin identity, skill, tool catalog, OAuth registration, and test environment. Use the same small set of operations to claim a turn, report progress, submit a result, and inspect its receipt across roles. Only the paired Dot and authorized daemon may use their respective operations. |

Keep the plugin package, Local-specific protocols, and relay implementation under this repository. The published Pantheon plugin is evidence for OAuth and event delivery. Consult its implementation for tested transport details. Share a library only where both products can use its interface without importing room membership, chat completion, or Local job policy. A Local user should be able to complete a run without creating a Pantheon room. [Adapter guide](agent-adapters.md) · [OpenAI MCP Events](https://developers.openai.com/plugins/build/mcp-events)

## Delivery milestones

### 1. Qualify Dot on a disposable project

Start with a minimal private plugin, registered test endpoint, Rust adapter fixture, and a disposable Git repository with a selected subdirectory. Limit this spike to one assignment in flight. Record the plugin version, host, permissions, timestamps, checkout, turn ID, and resulting Git evidence. Use the prior Pantheon Dot exchange as evidence for receiving a message. The following tests need a real Dot.

1. Pair the intended account and computer, subscribe, and leave the Dot idle. Send a planning turn. Verify a wake without a foreground prompt, a typed plan accepted by Local, and a receipt Dot can retrieve.
2. Send an editing turn to the same Dot. Use a unique marker available only in the assigned private checkout to verify the working directory. Have the task outlive its first event execution and return an actual edit. Record whether Dot edited directly or delegated to a local Work or Codex task.
3. Test the return path explicitly. Prefer a supported host handback to Dot followed by result submission. As a second design, trial a turn-scoped Local helper that a connected task can invoke to deposit its typed result directly into the supervised job. Local records the receipt and can notify Dot. Bind the helper to that one attempt and checkout, with a separate credential from the parent's plugin grant. Verify a duplicate handback produces the original receipt.
4. Repeat while the Mac disconnects and reconnects. Record what the host exposes for child identity, resume, and stop, and whether a second role can proceed while the first is waiting. Record required prompts and any manual recovery separately.

**Decision.** Proceed with unattended editing only once one return path works after the event execution ends, without a human copying a reply or triggering completion. If only short turns pass, continue with fixtures and qualify those operations individually. Keep long edits experimental until their return path passes. OpenAI documents event wake and local task creation. Callback, checkout targeting, and cancellation behavior are live test questions. [Dot tasks and computer requirements](https://learn.chatgpt.com/docs/dots/tasks-and-memory) · [Private connection testing](https://developers.openai.com/plugins/deploy/connect-chatgpt)

### 2. Add a role-independent turn contract and local journal

Start at dispatch, where Local knows the scheduler operation, harness role, profile snapshot, turn ID, round, and coordinator generation. Give Dot a versioned envelope containing those applicable fields plus assignment identity, attempt, input digest, context, expected output contract, and permitted workspace. Keep existing adapter requests and saved runs compatible. Map the caller's operation explicitly.

| Local operation | Dot receives | Local accepts |
| --- | --- | --- |
| Plan and repair direction | Coordinator role, selected subdirectory in the private integration checkout, planning session | Existing plan or repair schema and scheduler validation, including task dependencies and checks |
| Review and coordinator chat | Observer or chat role, its own session, relevant observations or ordered conversation | Existing observer actions or chat reply. Preserve pending blocker references, proposal acceptance, and the coordinator generation |
| Pricing and brief advice | Pricing instructions or a standalone advisor request | Existing price receipt parser or plain-text advice. The advisor runs before a run may exist. Give it its own scoped request ID and honor the caller's timeout and read-only project instructions |
| Worker, including verification and conflict repair | Milestone identity, private checkout, assigned base, allowed scope, peer mail, and operation-specific evidence requirements | Existing worker receipt. Exercise commits, exact reviewed files, clean-base verification, questions, findings, waits, and two-parent merge repair |

Persist remote attempts in SQLite, keyed by installation and local turn or standalone request. Use the existing job directory for logs and the supervisor's final result. Associate each remote session with its logical Local conversation. Preserve separate planning, observer, chat, and milestone sessions even when they share one Dot. Reconstruct prompts from Local's durable context when native resume is unavailable. Use existing worker limits and prevent a waiting turn from occupying the only capacity needed by its responder. [Dispatch](../src/run/mod.rs) · [Outcome types](../src/wire.rs) · [Advisor](../src/service.rs) · [Pricing](../src/pricing.rs)

**Acceptance.** A Rust fixture drives every row through its real Local caller. Use the same profile as coordinator and worker in one run, plus two independent runs with that profile. Check context, checkout, and receipt isolation. Verify that a legacy run and existing custom adapter still complete.

### 3. Implement durable delivery, acceptance, and cancellation

Use the local sequence **queued → claimed → result submitted → accepted or rejected**. Store waiting, cancellation, expiry, and uncertain execution explicitly. A worker question can complete the model turn while its milestone waits for the coordinator. Keep the event-delivery record, assignment claim, and Local acceptance receipt separate.

- Persist dispatch and an outbound delivery record together. Retry transport with the same turn and attempt IDs. Use a transactional outbox on the relay as well. A wake contains an opaque reference. Only an authenticated claim returns assignment data. A lost notification can be redelivered while the grant is valid.
- Bind a claim to the pair, assignment, attempt, expiry, and current owner. Check the coordinator generation for coordinator-owned operations and the milestone attempt for workers. A short claim can end while the job remains durable. Resume or reconcile the original assignment before starting another editing attempt.
- Store submitted bytes and their digest. Return a pending receipt while Local is offline. In Local's single-writer path, commit the acceptance decision, its receipt, and resulting run-state update together. If Git work finished before a crash, reconcile the pinned base, commit, parents, and checkout before replaying effects. Identical retries return the saved decision. Different contents for the same submission ID produce a conflict.
- On pause, cancel, expiry, revocation, or reassignment, fence further effects from the old attempt. Follow existing operation-specific stop rules. Request remote stop where supported and record the evidence. Quarantine a checkout with a possible live writer. Use a fresh clone for subsequent edits and defer cleanup until the original writer is resolved. Apply the same isolation to coordinator workspace access.
- Use a fake clock for delivery retries, lease expiry, and inactivity deadlines. Reconcile from the durable receipt and available host reference before consuming the existing bounded recovery budget. Surface a specific blocker and next action when the outcome remains uncertain. Record queue age, last confirmed progress, and time to acceptance for diagnosis.

**Acceptance.** Inject failure after local dispatch, after relay enqueue, after claim, after a Git write, after submission, and after acceptance before acknowledgment. Race duplicate claims, cancellation, and coordinator replacement against a result. Demonstrate one accepted state change, recoverable evidence at every interruption, and zero stale edits admitted to a candidate. [Supervisor](../src/supervisor.rs) · [Scheduler](../src/run/scheduler.rs) · [Failure recovery](architecture.md#failure-recovery)

### 4. Pair accounts and integrate the plugin with the workbench

Use the minimal relay from milestone 1 to implement the production contract from milestones 2 and 3. Give each daemon a device credential and use OAuth on the plugin side. Exchange a short-lived, single-use pairing code and show the matched account and machine before activation. Bind the subscription to this pairing. Scope each job to its run or standalone request and permitted actions. Derive the checkout on the daemon. A plugin-supplied path, account name, or role string cannot grant workspace access.

Limit relay payloads to the context needed by the assignment. Resolve explicitly referenced attachments and selected project inputs with local scope checks. Keep mail tokens, workbench credentials, private host conversation history, and unrelated files out of the envelope. Redact secrets from logs, document retention, and purge payloads after acknowledgment or expiry while retaining bounded retry receipts. Test wrong account, wrong installation, replay, revoked pairing, expired grant, and offline revocation at reconnect. Existing operator-only host approval and release controls stay with Local.

Register Dot in **Agent setup**, coordinator selection, and the worker pool. Show pairing, event readiness, and connected-computer availability separately when observable. Expose only qualified settings and delegation controls. Save effective settings and identity in the run snapshot. Use the existing Agents, Activity Log, and Metrics views for progress, child evidence, failures, and provider-reported usage. Preserve unknown usage and cost. Start mail at turn boundaries with exact read IDs and reviewed decision revisions. Enable live steering only after proving delivery to the intended active turn. [Agent mail](agent-adapters.md#agent-mail) · [Model routing](model-routing.md) · [Activity and metrics](architecture.md)

**Acceptance.** Pair, reconnect, revoke, and select Dot in either or both roles. Verify chat follow-ups, operator questions, unavailable computer, and late completion. Use the existing desktop and mobile browser suite, including refresh, Back, keyboard operation, loading, and failures.

### 5. Qualify an end-to-end run and release privately

Run deterministic CI with a temporary repo, fake clock, relay fixture, and quota-free Dot simulator. Add a relay contract suite against its actual persistence implementation or emulator and run the real HTTP and MCP event handshake. Map new dependencies in the CI selector. Keep native host trials opt-in.

For private acceptance, select Dot as coordinator and as one of two workers. Dot plans dependent milestones, activates checks through the existing scheduler, answers a worker question, and reviews the results. Its own worker edits the isolated checkout after the original event ends. A second agent consumes that commit. Verify the pinned candidate against the active suite and land in the disposable repository. Repeat selected cases with the daemon restarted, delivery duplicated, the Mac offline, and a coordinator replaced mid-review. Record which agent actually edited, whether cancellation was confirmed, and every human intervention. Retain redacted receipts and clean up disposable workspaces after verification.

Update the adapter guide, setup documentation, privacy and retention description, and recovery instructions with the behaviors observed. Verify the private package against the exact deployed relay and Local build. Disable new dispatch during rollback, drain or fence open attempts, and preserve local receipts and Git evidence. A public directory submission is a later release decision following private qualification. [Contributor checks and release procedure](../CONTRIBUTING.md)

## Delivery order and release criterion

Start with milestone 1. Its deliverable is a recorded choice of completion path and supported host capabilities. Milestones 2 and 3 establish the contract and recovery behavior. Use those results for the product integration in milestone 4. Milestone 5 qualifies the complete private release. The product is ready when Dot can own either side of a run and every dispatched turn reaches a verified result, a recorded cancellation, or an actionable recovery state within its configured deadline.

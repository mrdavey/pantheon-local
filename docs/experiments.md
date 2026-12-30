# Run a product experiment

Use a comparison when you can describe what would make one implementation better. In **Advanced settings**, select **Compare approaches against a baseline**. The starting Git revision is the baseline. Pantheon Local runs the active checks against it and the alternatives.

For example, the search fixture rewards relevant hits and sets a 5 ms latency limit. One implementation finds 10 hits but exceeds the limit. Another finds 7, stays within the limit and improves on the baseline’s 3. The second qualifies under that rule. [Comparison fixture](../tests/experiments.rs)

## Decide what qualifies

For pass/fail checks, put each command and its arguments in an array under `checks`. To compare measurements, add named `cases` and a `rule`. Each case uses a trusted standalone driver. Supply its absolute path in `driver`, or put the source in `program` and select its `interpreter`. The coordinator can propose an evaluator this way. Review its source and criteria before approval. Pantheon Local saves a fixed copy. The driver starts in the candidate checkout and reads a JSON object with `input`, `expected`, `sample`, and `seed` on stdin. Write one JSON result to stdout.

```json
{"pass":true,"observed":"Expected note ranked first","metrics":{"relevance":1,"latency":23.4}}
```

Use stderr for diagnostics. A required case must pass every sample. A missing, duplicate, or mismatched sample makes the comparison inconclusive and holds automatic selection. Declared metrics have a unit, a direction of `higher` or `lower`, and an aggregation of `mean`, `median`, or `p95`. Set `min_samples` and, for noisy results, a minimum improvement over the baseline and a minimum lead over the next candidate. Set hard limits using the metric's direction. With a held-back partition, the rule uses that partition for scores and still enforces all required checks. Keep private data and expected answers in the driver input. Pass only the product input to candidate code.

To compare previews using human judgment, set a `rubric` and a `preview` command in the recipe. Start **Blind review**, open both previews, then record a preference, tie or skip. The two identities stay hidden until you vote. Each review appears only in its original round and suite revision. A rubric calls for a human selection.

Pantheon applies coordinator-proposed suite revisions automatically during an active run. Use **Evaluation tools → Eval suite** to review or edit the suite. If you revise it from the CLI while review is paused, checks wait until you resume. A threshold change can reuse matching samples. Changes to the measured inputs or the evaluator’s temporary-directory policy require fresh samples. Older measurements remain available in the run history. **Measurements** shows how metrics vary across samples or rounds. Use **Compare case results** to inspect observations and errors behind the scores.

When you spot a missed edge case, choose **Give feedback** in **Experiment**. The coordinator can save it under **Evaluation tools → Project eval cases**. It becomes part of a run’s checks when an active suite references it. Reopen **Project eval cases** or **Project run history** to see the latest project records. Use **Load older revisions** or **Load older runs** to continue through the list.

To follow a problem across the run, open **Activity Log** and select **Failure recovery** under activity type. Open an entry for the evidence, source log and coordinator decision. **Explain this** sends that record to coordinator chat.

## Choose and refine

Open the **Experiment** view to see the recommendation and which implementation landed. Follow **View implementation** on a landed build to browse its files. **View decision details** shows the selection rationale and landing receipt, including the branch, commit, and time.

Choose an eligible result under **Selected implementation**. Changing the picker leaves the recorded decision and branch untouched. **Cancel selection** drops the proposed choice.

- With review or a hold in effect, choose **Select implementation**. You can land it separately after review.
- With automatic landing active, **Select and land** names the target branch. If deployment is enabled, **Land and deploy…** opens a confirmation with the implementation, commit, branch and destination.
- **Keep current version** records your decision to keep the baseline and holds automatic landing.

To borrow a strong feature from another candidate, choose **Combine aspects**, select the starting implementation and donors, and describe what should carry over. The resulting commit has its own checks and measurements.

After automatic landing, use **Improve this version** to create a follow-up on the latest target and reuse alternatives from earlier rounds. **Start another round** sends a new hypothesis or goal through the coordinator. Repairs and requested changes apply to the current round. Earlier rounds keep their results and decisions. After keeping the baseline, you can select an eligible implementation if you change your mind. In **Milestones**, milestones are numbered in the order they were added. Assignment details include the local date and time. Choose a milestone to see its assignment and result, or ask the coordinator to explain it. Choose **Details** beside the milestone title to expand the assignment. Its activity list updates live and opens the same turn log as **Activity Log**. If a worker gets blocked, the coordinator reviews the cause and can send it back with a correction or assign a replacement. Open **Superseded by** to follow the replacement. Use **Activity Log** for logs across the run, **View diff** to inspect changes by file, or **Implementations → View details** to browse its committed files.

New workbench runs default to **Auto-land**. The approved rule or a single passing implementation can advance a clean target. Use **Hold auto-land** before landing or **Require review** to lower authority for the current run. An unresolved conflict stays in a private checkout. If the target moves, Pantheon Local rebuilds and checks against the new revision.

## Deploy through a project adapter

Create `destinations.json` in your Pantheon Local state directory. Run `swarm doctor` to locate it. Each name identifies one release destination. Choose one canonical name per destination.

```json
{
  "production": {
    "executable": "/absolute/path/to/release-adapter",
    "environment": ["MY_DEPLOY_TOKEN"],
    "rollback": true
  }
}
```

The executable takes one argument and reads a JSON request with `operation`, `destination`, `commit`, `source`, `artifact`, `digest`, and `previous` as applicable.

| Argument | Behavior |
| --- | --- |
| `build` | Build from the supplied verified source directory. Write one regular file at the artifact path. |
| `verify` | Check that exact artifact. Exit successfully to allow promotion. |
| `status` | Print the current artifact identity and health as JSON, such as `{"digest":"sha256:…","healthy":true}`. |
| `deploy` | Promote the supplied artifact and digest. Use the operation ID for idempotency. Check the expected previous digest when the provider supports conditional updates. |
| `rollback` | Restore the previous known digest when supported. Use the operation ID and verify the expected current digest. |

Pantheon verifies the adapter digest before each invocation. Only the status, deploy and rollback phases receive the configured environment variables. Keep the adapter outside the worker checkout and make its behavior independent of mutable candidate scripts during credentialed phases. Test the adapter with a disposable destination. The [filesystem fixture](../examples/fixture-release.rs) shows the protocol.

Choose **Auto-land and deploy** and the destination when starting a run. Automated delivery can run as soon as the checks and selection allow it. To pause a queued release, use **Hold release** before promotion. **Resume release…** asks you to confirm the commit and destination. **Cancel release** ends that release before promotion. Status must return both fields. Use an empty digest for a destination with no current release. If the verified artifact is already live and healthy, Pantheon Local records the match and skips promotion. Pantheon reads the live digest and health immediately before promotion or rollback and checks the result afterward. If the previous artifact has become unhealthy or another publisher has changed the live digest, promotion stops. A healthy match counts as deployed. Pantheon never schedules a rollback for a promotion it knows it skipped. If the promoted artifact has recovered, it stays live. Otherwise a failed health check can restore the previous digest when the adapter supports rollback.

After a possible promotion, the destination stays reserved if the daemon cannot confirm live status or start a required rollback. Use **Check live state** to reconcile the recorded attempt. The daemon can then finish a pending rollback without repeating the deployment.

For a CLI comparison, pass `--compare --recipe recipe.json` to `swarm start`. Choose `--delivery auto` for auto-land or `--delivery deploy --destination production` for deployment. Use `swarm help` for command syntax.

When a check failed because a local dependency was unavailable, restore it and run `swarm recheck-candidate RUN --candidate ID --text "Test resource restored"`. Pantheon reruns the approved suite at the same commit and records a new evaluation turn. The coordinator can request this directly with `recheck_candidate` between evaluations. Resuming an interrupted check uses the pinned commit in a fresh checkout. Adding work, accepting a repair or rebuilding after a branch moves retires failed checks on the old work. Opening the output folder shows the latest recheck checkout. Their logs remain available.

After a macOS browser check fails, the evaluator uses the original log to identify startup aborts, denied desktop service access or a native sandbox initialization error. For Chrome profile socket errors it can also test a private Unix socket under the same evaluator permissions. Diagnostics never launch another browser. A page assertion remains a check failure.

A Chrome ProcessSingleton error can come from a socket directory even with a new profile. For a check that needs a local server, verify it can listen before starting Chrome. If Chrome aborts during startup or the worker cannot reach WindowServer or Launch Services, preserve the error and route the check to a compatible isolated runner. Repeating the launch on the same restricted Mac can trigger another system crash dialog. Playwright's default headless launch and a project that requires Chromium's own process sandbox exercise different settings. On macOS a renderer can report `sandbox initialization failed: Operation not permitted` inside the evaluator's Seatbelt sandbox. Record that as an environment failure and use a compatible isolated runner for checks that require both sandboxes. Keep the browser sandbox enabled when testing that requirement.

If the normal evaluator cannot run command checks, the coordinator can issue `request_host_verification` with the failed candidate ID. In **Needs you**, review the commit and command arguments, then select **Approve one host run** to execute them as your local account. Pantheon uses a fresh checkout, records the runner and result, and resumes the run’s delivery policy. An ordinary recheck still uses the normal evaluator. The approval is consumed once, including across a service restart. A failed or uncertain attempt keeps its log for review.

To run a host check from your terminal, use `swarm verify-on-host RUN --candidate ID --commit FULL_SHA --recipe approved.json`. Export the active recipe unchanged. Optional `--check-env inputs.json` takes one object of environment values per command, in order, for explicit test assets or a local game URL. The CLI runs the commands as your local user in a fresh checkout with a private home and temporary directory. Review the code, commands, and inputs before authorizing this for that commit. The service can record the completed receipt after an in-flight evaluation finishes with `swarm record-verification RUN --task RECEIPT_ID`. Activity identifies the host verification, keeps its log, and preserves earlier failed evaluations. Measured cases and rubric decisions use their normal evaluation paths.

# Pantheon Local

Give your coding agents one brief. Pantheon Local splits the work across separate Git checkouts on your computer and tests the changes together. Review the resulting commit or let Pantheon merge it when the checks pass.

## When to use it

- **Split one change across a team.** A coordinator can assign the API, interface, docs and integration check to four workers in separate checkouts. It clarifies what matters, passes decisions to the workers that need them, and brings unresolved questions to **Needs you**. Independent work continues. [Team coordination](docs/model-routing.md) · [Example briefs](examples/README.md)
- **Choose between implementations.** Test the starting commit and each alternative against the same checks. For search, that might mean finding more relevant results within a latency limit. Review the diff and measurements, keep the baseline, or combine parts of two candidates and test again. [Experiments and delivery](docs/experiments.md)

[Screenshot walkthrough](#screenshot-walkthrough) · [Project website](https://pantheon.talk/local)

## Quick start

### Build from source

On macOS or Linux, install rustup, Node.js 24, Git 2.39 or newer, and a coding-agent CLI. From the repository root, build the React workbench and launch the Rust executable.

```sh
npm --prefix web ci
npm --prefix web run build
cargo build --locked --release
./target/release/swarm open
```

On macOS, you can also download the prebuilt archive from [GitHub Releases](https://github.com/mrdavey/pantheon-local/releases), extract it, and double-click **Open Pantheon Local.command** or run `./swarm open` from its folder. On Linux, use the source build above. To create a Linux archive, follow the [packaging instructions](CONTRIBUTING.md#release-archives).

In an interactive terminal, `swarm` and `swarm open` open the browser and show a rotating Pantheon mark while the workbench is online. Keyboard shortcuts appear in bold cyan when terminal colors are enabled. Click the local address or press **Enter** to open the signed-in workbench. Update notices appear below the address and link to the release. Keep the service window open. **Ctrl+C** stops the service in its original window or closes a reconnected view. Use `REDUCE_MOTION=1` for a still mark or `SWARM_PLAIN=1` for plain text. `swarm serve` and redirected output always print the link.

Below the link, the terminal shows the run ID, status, number of agents working, and settled tokens. It refreshes every two seconds, even with reduced motion. Settled tokens update as turns finish. If you have several runs, the launcher favors runs with agents working, then open runs, with the newest first in each group.

### Start a run

1. Configure your agent in its CLI or Hermes Desktop. Open **Runs → + New run** (or **Runs** for your first run), describe the goal, and attach any reference files. A new team starts with one coordinator and three workers. To add a worker, open **Team → Add agent**, choose an agent profile and model settings, then select **Add worker**. Workers can share a profile and use different models.
2. Confirm the project folder (it defaults to the folder where you ran `swarm open`). If you used **Improve brief**, edit the suggestion and select **Use suggestion**, or dismiss it to keep your original. Select **Start run**, or press **⌘ Enter** on macOS or **Ctrl Enter** on Linux from the prompt.
3. Answer planning questions on **Dashboard** or **Milestones**. Workers start as soon as the plan is ready. Follow assignments in **Milestones → Map** and monitor usage in **Metrics**. Pantheon runs the coordinator’s acceptance checks automatically when the milestones finish. Passing work auto-lands when your target branch has clean tracked files and the merge can preserve local files unless you choose **Review before landing** in **Advanced settings**. After landing, Pantheon moves the run’s worker folder to Trash. [First run and troubleshooting](docs/getting-started.md)

### Find work

Use **Jump to** in the header or press **⌘ K** on macOS or **Ctrl K** on Linux. Find a run by title, project path, ID or status. While a run is open, type a view name such as “Activity Log”. Use ↑ and ↓ to select a result, Enter to open it or Escape to return to your draft.

**Runs** groups work into **Active**, **Waiting**, **Landed** and **Stopped**. Choose **Waiting** to find questions, blockers, budget holds and work ready for review. Search by name, project or ID, or select an exact status. Click a column heading to sort. On narrow screens use **Sort by** and the direction button. Select a row to open its workspace, then use the browser’s Back button to return to the filtered list. Collapse the sidebar with the divider button to see each recent run’s initials and status dot. The dot becomes a spinner while an agent is working. Hover over or focus a shortcut for the full run name and status. Rename any run in **Run settings → Run name**. Open the project from the run title, or use **Run settings → Workspace** for the working folder, target branch, and full brief. Run tabs, milestones, and filtered activity and metrics views have their own URLs. Bookmarks reopen in an authenticated workbench session on the same local server.

## Screenshot walkthrough

These screens use local fixture agents to show a quote export and a separate search experiment.

### 1. Start with a brief

Describe the change and choose the Git project that should receive it.

![New run form with a quote-export brief, the project folder, and a team of four agents](docs/screenshots/new-run.png)

### 2. Choose your team

Open **Team** and choose a coordinator. Use **Add agent** to pick each worker’s profile, model and thinking effort. The example uses two workers, `writer` and `second`. Select **Settings** beside a worker to change just that agent. Choose **Done**, then **Start run**. The coordinator uses its profile name with a coordinator suffix, such as `codex-coordinator`. Native workers get names such as `codex-scout`. Before planning, Pantheon checks the team and reports any model or effort corrections in coordinator chat.

![Team dialog with a coordinator and two independently configurable workers](docs/screenshots/worker-pool.png)

Runs open on **Dashboard**. Answer questions here, open a blocked milestone, or use **Review work** to inspect a passing implementation before landing. The dashboard also shows milestone progress, settled tokens, elapsed time and recent messages. Scroll a list to **See all**, or select a row to open that entry. Dashboard and Metrics share the run clock.

![Quote-export dashboard showing milestone progress, settled tokens, elapsed time, working agents, and recent activity](docs/screenshots/run-dashboard.png)

### 3. Talk to the coordinator during a run

Open **Coordinator chat** and type a question or request. You can keep sending while a reply is in progress. Codex can take plain-text follow-ups in the active chat turn. Other coordinators process follow-ups in order, as do messages with attachments or linked evidence. In this example, the coordinator reads a timing request from an attached file. Asking “Add a timing milestone” produces a proposal to measure the export after it’s ready. Review the milestone, then select **Add to run** to accept it and add its check to the suite.

If the connection drops while you send, reopen the run in the same tab and retry the unchanged draft. Pantheon checks for a saved receipt so the coordinator gets the request once. Reloading the page clears unsent text and attachments.

Open **Agent messages** to follow the team’s exchanges and see who received each message. Select **Map** to see directed message counts across the run. Select a connection to read all messages between those agents in both directions. Use **Earlier messages** to load more. In **Agents → Output**, open or highlight a message to keep your place. **Show newer output** returns to the latest page. [Agent messaging guide](docs/architecture.md#agent-messages)

![Coordinator chat with an attached work note and a reply about measuring latency](docs/screenshots/coordinator-chat.png)

### 4. Follow the work in Milestones → Map

Use **Table** to sort by milestone number, owner, status or completion time. On a narrow screen, choose a field above the rows and use the arrow to reverse the order. The URL preserves your sort.

Two workers can write the export and its documentation in parallel. The line from **Write the open quotes export** to **Record export timing** shows which task must finish first. Select a milestone to read the coordinator’s assignment explanation and inspect its activity or a worker name to highlight their assignments.

![Milestone map with an independent documentation task and a timing task connected to the export it depends on](docs/screenshots/milestone-map.png)

### 5. See where the tokens went

Open **Settled token breakdown** on Dashboard or Metrics for the entire run. Input, output and **Uncategorized** add up to the settled total. Expand the breakdown to see how much input was read from cache, written to cache or counted as other input. Other input includes input with no reported cache activity. Total-only receipts stay uncategorized. Live turns join the breakdown once their usage settles.

In **Metrics → Usage by agent and model**, click a row to see its settled tokens by category. The row counts final receipts in the selected time range and follows the agent, model and role filters.

In **Metrics**, the steps in the chart show cumulative token use over the run. Filter by agent, model, role, or time range to investigate a jump. If a turn has no price, **Fetch token prices** requests the rates needed to estimate its cost.

![Metrics showing agent and model filters, token use, estimated cost and the option to fetch missing prices](docs/screenshots/run-metrics.png)

### 6. Review the landed implementation

Under **Implementations**, the **Passed** and **Landed** badges show that the build passed its checks and reached the target branch. Open **View diff** to inspect the change, **View checks** to see what ran, or **View details** to browse the committed files.

For a comparison awaiting your decision, choose an implementation in **Experiment** and review the action beside the picker. Changing the picker alone leaves the run unchanged. [Selection and deployment](docs/experiments.md#choose-and-refine)

![Quote export with three milestones combined into a landed implementation, alongside actions to inspect it or start a follow-up run](docs/screenshots/landed-implementation.png)

### 7. Compare competing implementations

In this **Experiment**, the candidate with the most relevant hits exceeds the 5 ms latency limit. The balanced candidate improves on the baseline and stays within the limit. Open **View decision details** to see why it landed.

![Search experiment plotting relevance against latency, with the 5 ms limit marked and the balanced implementation shown as landed](docs/screenshots/experiment.png)

## What runs where

Use the working folder link in **Run settings → Workspace** to open the selected project directory. The Dashboard lists working agents first, shows reported token growth over time, and lets you scroll through activity and messages inside their cards. Once a build passes, the dashboard links to **Implementations**. The latest landed build appears first with a **Landed** badge. **Start new run** opens a blank brief for its folder and branch. **Find and fix bugs** starts a correctness run with the original swarm. Both follow-ups link to their source run. Open **Related runs** on the source to see its follow-ups. Select **View details** to browse that build’s committed files, or **View final milestone** for its assignment. **Milestones** offers table, map, and Kanban views. Select a row to open its details, follow a dependency to its milestone, or sort by completion time. Use **Add task** or **Coordinator chat** to propose more work. **Agents** lists the run’s coordinator, workers and reported subagents. Open one to inspect live or saved output and raw logs. Under **Agents**, use **Agent messages** for conversations or **Activity Log** to search across turns. **Metrics** shows the number of agents currently working, elapsed time, tokens and estimated costs by agent and model. Each agent uses its own tools, permissions and provider account. Hosted providers receive the context their CLIs send. Use trusted projects and scripts. [Architecture and adapter contract](docs/architecture.md)

## Contribute

[Development checks and bug reports](CONTRIBUTING.md) · [Apache-2.0 license](LICENSE) · [Notice](NOTICE)

To connect another coding harness or contribute a built-in integration, follow the [agent adapter guide](docs/agent-adapters.md).

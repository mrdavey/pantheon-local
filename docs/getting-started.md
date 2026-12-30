# Start your first run

## Open the workbench

Follow the [source build instructions](../README.md#build-from-source), or run `./swarm open` from an extracted archive. Keep Terminal open while you use the workbench. Click the displayed HTTP address using your terminal’s link gesture, or press **Enter** to open the browser. The link includes the session key in its destination. Typing the short address in a fresh tab requires opening the workbench from Terminal to sign in. When an update appears below the address, click it for release details.

## Move between runs

Open **Jump to** with the search button or **⌘ K** on macOS and **Ctrl K** on Linux. Search for a run, project, status or run ID. When a run is open, you can also jump to a view such as Metrics or Agent messages. Use the arrow keys and Enter, or tap a result. Escape returns focus to the previous control.

On **Runs**, choose **Waiting** for runs with a question, a blocker, a token limit or a result to review. Selecting an exact status replaces the group. Search, filters and sort order survive a refresh. **Clear filters** restores the full list when nothing matches.

## Connect an agent

**Agent setup** checks for Git and installed agent profiles. Select **Use** beside a configured agent, or open **Set up an agent** for installation and sign-in instructions. Select **Check again** to refresh the list.

| Agent | Setup |
| --- | --- |
| Codex | Run `codex login`. [Install Codex](https://developers.openai.com/codex/cli/) |
| Claude Code | Run `claude auth login`. [Install Claude Code](https://code.claude.com/docs/en/quickstart) |
| Hermes | Configure your local agent in Hermes Desktop. Select **Hermes · default** or a named Desktop profile as coordinator or worker. Each turn starts or resumes a separate ACP session using that profile. [Install Hermes](https://hermes-agent.nousresearch.com/docs/getting-started/quickstart) |
| Antigravity | Run `agy` and finish sign-in. [Install Antigravity](https://antigravity.google/docs/cli-getting-started) |

For Hermes, Antigravity and custom adapters, **Installed** confirms the executable was found. Check provider access in the CLI.

## Start and review your first run

1. Open **Runs**, choose **+ New run** if you already have runs, then enter a checkable goal. For example, “Create `hello.txt` containing `hello` followed by a single newline.” Use **Attach files** or drop reference files into the brief (up to 16 files, 16 MiB combined). The team receives private file copies and short text excerpts. **Improve brief** suggests an editable version. Codex uses GPT-6 Luna and Claude Code uses Haiku, both with medium reasoning. Hermes and Antigravity use a known compact model from the same provider and medium reasoning when their sessions offer those settings. Custom adapters control their own models.
2. Confirm the project folder and open **Team** to choose your coordinator and workers, adjust their model settings and set a subagent limit. The folder defaults to where you ran `swarm open`. Use **Browse…** to change it. Commit the edits you want agents to build on, then select **Start run**. With the prompt focused, **⌘ Enter** or **Ctrl Enter** also starts a ready run. Select **Use suggestion** to apply your edits or **Dismiss** to keep the original. Fix any attachment or settings errors before starting. Runs open on **Dashboard**. Select a card to see its milestones, agents, messages, activity, metrics, experiment or successful implementations.
3. Answer planning questions on **Dashboard**. If you switch to **Milestones** as you type, the same draft is there. Workers start as soon as the plan is ready. Pantheon runs the coordinator’s acceptance checks automatically when the milestones finish. To inspect or edit the suite, open **Experiment → Evaluation tools → Eval suite**.
4. After an implementation passes, open **Implementations**. For a run awaiting review, **Review work** opens the implementation without landing it. **View details** browses the committed project files and renders Markdown. **View final milestone**, **View checks** and **View diff** show how the result was produced. New workbench runs auto-land a passing candidate when the target has clean tracked files and the merge can preserve local files. To review first, choose **Advanced settings → Delivery → Review before landing** before starting the run.

You can visit **Agent setup** without losing an unfinished brief. **Jump to → New run** opens your ordinary draft. A follow-up from **Implementations** keeps its own text, attachments, branch and delivery settings. Reloading the page clears these drafts.

Open **Run settings → View brief** to read the formatted request in a larger dialog. It previews uploaded images and supported text files and provides downloads for other attachments. In **Needs you**, answer a question or retry a blocked milestone. A retry keeps the token target. If you have reached it, **Remove target and retry** removes the target for the entire run. **Dismiss** moves it to **Show history**, where you can restore it. A blocking question still needs an answer. The open **Coordinator chat** shows what the coordinator is doing. Use **Milestones → Map** to inspect a worker’s assignments and their dependencies. [Team coordination](model-routing.md)

Open **Run settings** from the gear on the run page to pause, resume, require review, or delete the run. Deletion removes its history and private checkouts once work has stopped. Your project and landed commits stay on disk. Closing the tab leaves the service running. Reopen the launcher to reconnect, or press Control-C in Terminal to stop the service.

## Inspect a run

In **Run settings → Workspace**, the working folder opens the project directory selected at the start of the run. Workers use isolated milestone checkouts so they can edit in parallel. Passing work appears on the target branch when it lands. New runs keep their milestone checkouts under **Pantheon work &lt;run ID&gt;** inside the selected project. After landing, Pantheon moves that run’s folder to the system Trash. You can recover worker-only files there until you empty Trash. A follow-up round creates a fresh folder when its first worker starts. When you upgrade, Pantheon also cleans up folders recorded for previously landed runs. A stopped run keeps its project-side files, including when you delete the run.

The workbench opens in dark mode. Use **Appearance** in the top bar to choose Light or follow your system.

In **Milestones**, switch between **Table**, **Map**, and **Kanban**. Select any table row or board card to open its details. Sort by milestone number, owner, status or completion time. Choose a table heading twice to reverse the order. On narrow screens, use the field and arrow above the list. Back and refresh restore the order. **Completed** shows local date and time and keeps milestones without a completion time at the bottom. Select a dependency in the details panel to open that milestone, including work from earlier rounds.

On the map, choose a colored worker filter to dim other workers’ assignments. Choose **All** to clear it. Select an assignment to trace its prerequisites and downstream work. Click the canvas to clear the chain. Selecting the card opens the same assignment sidebar as the table and board, including status, tokens, estimated cost, duration, and **Explain this**. Elapsed time starts at the first worker turn and includes waits between attempts. It updates each second during work and shows the final duration after completion. **Full screen** expands the map and Escape returns to the run.

Choose **Add task**, describe the work and select **Request milestones**. Review the proposal in **Coordinator chat**. Select **Add to run** to accept it. Any extra checks join the run’s suite. You can also request milestones in coordinator chat. Adding work after landing starts a new round.

Open **Agents** to see the coordinator, workers, and their delegated assignments. Select an agent or assignment to open its latest output. Use **Turn** to inspect earlier attempts. **Output** shows messages, commands, errors and any reasoning the harness publishes. **Raw log** shows the captured log records. **Pause updates** holds your place while the turn runs. Choose **Show newer output** to catch up, even if the turn has already finished. A reasoning-token count appears when the harness reports one.

Open **Agent messages** to follow the run's group conversation. Each message names the sender and recipients. In **Map**, select an arrow to open both agents’ messages, including earlier topics and replies in either direction. Open **Delivery details** to see who acknowledged it, which deliveries are still queued, and which messages go through a parent. Select **View turn** beside a receipt to open its activity log. Follow a reply to read its thread. **View messages** in Agents and milestone details opens a filtered timeline. Use **Coordinator chat** to give direction.

Native subagents appear under the turn that started them when the harness identifies them. If an agent only reports the result, you’ll see **No transcript available for this subagent.** The run keeps its recorded logs after landing or stopping, including across service restarts. Deleting the run removes these saved logs.

Use **Coordinator chat** at the bottom to show or hide the dock. The chat floats over the current tab. Minimize it to reach content underneath. The dock’s full-screen button opens the **Coordinator chat** tab. Your conversation and current draft follow you between the two views. You can send follow-ups while the coordinator is replying. **Queued** means the message is waiting. **Delivered to active turn** means Codex accepted the update during its current reply. The composer shows the coordinator’s agent, model, and thinking effort. In the tab, choose **+ → Attach files** to send up to 16 files totaling 16 MiB with a message. If a file is rejected, correct the selection or dismiss the error before sending. Chat and **Add task** accept up to 6,000 UTF-8 bytes per message.

In **Metrics**, choose an agent, model, role or time range. Time ranges end at the last activity for an idle run. Drag across a line or bar chart to zoom, or use the sliders under **Zoom time range**. The bars stack usage by agent and model. Hover or tap a segment to see its usage, or focus a segment and move between segments with the arrow keys. Open **Chart data** for exact values. Choose the pie view to compare shares. When an agent has a negative adjustment for the selected range, stacked bars show the signed values. Expand an agent and model to see their settled tokens for that range. **Fetch token prices** asks the coordinator to look up published rates for missing estimates. See **How cost is calculated** for sources.

## Continue working on a project

- **New feature or project expansion.** On a landed entry in **Implementations**, choose **Start new run**. The blank brief opens with the original project folder and landing branch selected. You can edit both before starting. Commit any manual edits you want included. The new goal gets its own brief, milestones, and metrics.
- **Check the landed code.** Choose **Find and fix bugs** on the landed entry. The original coordinator and worker profiles start a separate run at the latest commit on that branch. They use the original objective to reproduce problems, fix them, and run acceptance checks. When checks pass without edits, their results appear in the milestone details.
- **Refine the previous result.** Choose **Experiment → Start another round** to try a new goal in the same run. If several implementations were built and one has landed, **Improve this version** lets you combine it with parts of the alternatives.
- **Missing work in the current goal.** Choose **Milestones → Add task** to review and add the coordinator’s proposed milestones to this run.

## If setup gets stuck

- **Project folder has files but no commits.** Choose an empty folder for a new project. To use existing files, use **Advanced settings → Files to import at the start → Choose files…**. Select multiple files, choose **Add more files…** to add another batch, or remove individual entries before starting. These files become the first Git commit. Pantheon checks the selection before initializing a new repository. Once Git initializes the folder, it stays a repository if setup stops. If Pantheon reports that the first commit was saved but the index update failed, resolve the Git error and run `git restore --staged -- <selected-files>` for the imported files. Retry with the initial import selection cleared.
- **Folder access denied on Mac.** In System Settings → Privacy & Security → Files & Folders, allow your launching terminal to access the project folder, then reopen the workbench. You can also choose a project outside the protected folder.
- **Browse is unavailable on Linux.** Enter the project path, or install Zenity or KDialog on the computer running Pantheon Local.
- **A worker stopped after committing.** If the worker reported a blocker, retrying asks it to confirm the existing commit. If you reviewed and committed a repair in its checkout while it was blocked, **Retry milestone** can recover that new commit after checking the work.
- **Landing is waiting on a worktree.** Run `git worktree list` to locate the target. Use the branch’s exact name and capitalization. Check for a moved worktree and finish any Git operation using the branch. If two worktrees have the target checked out, switch one to another branch. Then retry landing.
- **Git is missing.** Install Git and check `git --version`. Configure your Git name and email if the first commit asks for them.
- **An agent is missing.** Check its version in Terminal, then launch the workbench from the same shell.
- **A turn fails.** Open **Activity Log** and select a turn to read its log. Search or filter turns by agent, status or type, change the order, and page through the results. Expand individual events to see their details. The newest messages appear at the top with local date, time and age. During a live turn, the latest page refreshes every two seconds. Scroll down or choose **Pause updates** to hold your place. Use **Older** and **Newer** to browse, then **Latest** to return to the newest output. Earlier runs can show **Time unavailable** for messages saved without a timestamp. For provider errors, check access in the agent CLI.
- **You need a named profile.** Run `swarm doctor` (or `./swarm doctor` in the archive folder) to locate `profiles.json`. Adapt `examples/profiles.json`, then reopen **Agent setup**.

Choose the status in coordinator chat to open the full **Activity Log**. Search or filter by type, agent, and status. Each active filter has an **×** to remove it. Select an activity row to read the log. **Explain this** in the detail header sends the selected activity, milestone, or implementation to coordinator chat. On Ctrl+C, the interactive launcher returns to the terminal with a confirmation that you can close the window.

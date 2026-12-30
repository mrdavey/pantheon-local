import { Input } from "./components/ui/input";
import { Label } from "./components/ui/label";
import { Button } from "./components/ui/button";
import React, { useState } from "react";
import { Dialog } from "./dialog.jsx";
import { runTitle, runProjectPath, overTokenTarget } from "./run-summary.js";

import { FileText, FolderOpen } from "lucide-react";
import { RunBrief } from "./run-brief";
import { branchName } from "./review";
import { profileLabel, runModel } from "./setup";

export function RunSettings({
  run,
  openWorking,
  briefOpen,
  setBriefOpen,
  api,
  send,
  remove,
  busy,
  error,
  onClose,
}) {
  const [confirm, setConfirm] = useState(false);
  const [draftName, setDraftName] = useState(null);
  const currentName = runTitle(run);
  const name = draftName ?? currentName;
  const normalizedName = name.trim().replace(/\s+/g, " ");
  const tooLong = Array.from(normalizedName).length > 80;
  const canRename = normalizedName && !tooLong && normalizedName !== currentName;
  async function rename(event) {
    event.preventDefault();
    if (canRename && await send(run, {kind:"rename", text:normalizedName})) setDraftName(null);
  }
  const paused = run.state === "stopped";
  const landed = run.state === "landed";
  const overBudget = overTokenTarget(run);
  const active = run.turns?.some((turn) => turn.state === "running") || Boolean(run.landing);
  const pendingRelease = run.releases?.some(
    (release) => !["deployed", "rolled-back", "failed", "superseded", "cancelled"].includes(release.state),
  );
  const reason = pendingRelease
    ? "Resolve the pending release before deleting this run."
    : !paused && !landed
      ? "Pause the run before deleting it."
      : active
        ? "Wait for active work to finish before deleting this run."
        : "";
  const workspace = runProjectPath(run);
  function agent(name) {
    const profile = run.profiles?.[name],
      { model, effort } = runModel(profile);
    return (
      <div key={name}>
        <strong>{profileLabel(name, profile)}</strong>
        <small>
          {model} · {effort}
        </small>
      </div>
    );
  }
  return (
    <Dialog
      className="run-settings-dialog"
      title={confirm ? "Delete this run?" : "Run settings"}
      onClose={onClose}
    >
      {confirm ? <p className="settings-title">{currentName}</p> : <form className="run-name-form" onSubmit={rename}>
        <Label htmlFor="settings-run-name">Run name</Label>
        <Input id="settings-run-name" value={name} onChange={event => setDraftName(event.target.value)} required
          aria-invalid={tooLong || undefined} aria-describedby={tooLong ? "run-name-limit" : undefined}/>
        <Button type="submit" variant="outline" disabled={busy || !canRename}>Rename</Button>
        {tooLong && <small id="run-name-limit">Use 80 characters or fewer.</small>}
      </form>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {confirm ? (
        <>
          <p>
            Permanently delete this run’s history, logs, and private checkouts. Your project folder and
            landed commits stay on disk.
          </p>
          <div className="actions">
            <Button variant="outline" autoFocus onClick={() => setConfirm(false)}>
              Cancel
            </Button>
            <Button variant="outline" className="danger" disabled={busy || !!reason} onClick={remove}>
              Delete permanently
            </Button>
          </div>
        </>
      ) : (
        <>
          <section>
            <h3>Workspace</h3>
            <dl className="settings-details">
              <dt>Working folder</dt>
              <dd>
                {workspace ? (
                  <Button variant="link" className="folder-path" disabled={busy} onClick={openWorking}>
                    <FolderOpen />
                    {workspace}
                  </Button>
                ) : (
                  "Available when work starts"
                )}
              </dd>
              <dt>Target branch</dt>
              <dd>{run.repo?.Target ? branchName(run.repo.Target) : "Current branch"}</dd>
            </dl>
            <Button variant="outline" className="view-brief" aria-haspopup="dialog" onClick={() => setBriefOpen(true)}>
              <FileText />View brief
            </Button>
            {briefOpen && <RunBrief run={run} api={api} onClose={() => setBriefOpen(false)} />}
          </section>
          <section>
            <h3>Team</h3>
            <dl className="settings-details">
              <dt>Coordinator</dt>
              <dd>{agent(run.input.coordinator)}</dd>
              <dt>Workers</dt>
              <dd>{run.input.workers.map(agent)}</dd>
              <dt>Team size</dt><dd>{run.input.workers.length + 1} agents including the coordinator</dd>
              <dt>Subagents</dt>
              <dd>
                {run.input.subagents === false
                  ? "Off"
                  : run.input.subagent_limit
                    ? `Up to ${run.input.subagent_limit} at once`
                    : "Unlimited"}
              </dd>
            </dl>
          </section>
          <section>
            <h3>Run controls</h3>
            <dl className="settings-details">
              <dt>Delivery</dt>
              <dd>
                {{ review: "Review before landing", auto: "Auto-land", deploy: "Auto-deploy" }[
                  run.input.delivery || "review"
                ] || run.input.delivery}
                {run.input.delivery === "deploy" && <> to <strong>{run.input.destination}</strong></>}
              </dd>
            </dl>
            {(!landed || overBudget) && (
              <div className="actions">
                {(["stopped", "blocked", "budget"].includes(run.state) || overBudget) && (
                  <Button
                    variant="outline"
                    disabled={busy || (paused && active)}
                    onClick={() =>
                      send(run, { kind: "resume", tokens: overBudget ? 0 : run.input.token_target })
                    }
                  >
                    {overBudget ? "Continue without token target" : "Resume"}
                  </Button>
                )}
                {!landed && !paused && (
                  <Button variant="outline" disabled={busy} onClick={() => send(run, { kind: "stop" })}>
                    Pause run
                  </Button>
                )}
                {!landed && !!run.input.delivery && run.input.delivery !== "review" && (
                  <Button
                    variant="outline"
                    disabled={busy}
                    onClick={() => send(run, { kind: "delivery", text: "review" })}
                  >
                    Require review
                  </Button>
                )}
              </div>
            )}
          </section>
          <div className="settings-delete">
            <Button
              variant="outline"
              className="danger"
              disabled={busy || !!reason}
              onClick={() => setConfirm(true)}
            >
              Delete run
            </Button>
          </div>
        </>
      )}
      {reason && <p className="muted">{reason}</p>}
    </Dialog>
  );
}

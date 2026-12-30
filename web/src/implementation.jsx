import { changeRoute } from "./navigation";
import { Badge } from "./components/ui/badge";
import { Button } from "./components/ui/button";
import React, { useState } from "react";
import { ConfirmAction, Dialog } from "./dialog.jsx";
import { branchName } from "./review";
import { Markdown } from "./markdown.jsx";
import { shortSummary } from "./run-summary.js";

function taskName(id) { return id.replace(/[-_]+/g, " "); }

export function ImplementationLink({run, candidate, children}) {
  const href = "?" + new URLSearchParams({page:"run",run:run.id,tab:"implementations",candidate,detail:"files"});
  return <Button asChild variant="link"><a href={href} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    event.preventDefault();
    changeRoute({page:"run",run:run.id,tab:"implementations",candidate,detail:"files"}, {reset:true});
  }}>{children}</a></Button>;
}

export function implementationLabel(candidate) {
  if (!candidate) return "Implementation";
  if (candidate.baseline) return "Baseline";
  const tasks = candidate.tasks || [];
  if (!candidate.name || candidate.name === tasks.join(" · ")) {
    if (tasks.length > 1) return "Combined implementation";
    return tasks.length ? taskName(tasks[0]) : "Implementation";
  }
  return shortSummary(candidate.name, 64);
}

// Selection can start automatic delivery. A held deployment also runs when
// someone lands the implementation manually, or turns automation back on.
export function DeliveryAction({ run, candidate, command, act, disabled, children }) {
  const resume = command.kind === "unhold";
  const automatic = !run.held && run.repo.Target && ["auto", "deploy"].includes(run.input.delivery);
  const landing = command.kind === "land" || (command.kind === "select" && automatic);
  const branch = branchName(run.repo.Target) || command.text?.trim();
  const variant = resume ? "outline" : "default";
  if (run.input.delivery === "deploy" && (landing || resume)) {
    // A changed target or candidate requires a fresh confirmation.
    const key = JSON.stringify([command, branch, run.input.destination, run.round, run.policy, candidate?.id, candidate?.commit]);
    const identified = candidate && !candidate.baseline && (!resume || ["recommended", "selected"].includes(run.selection?.state));
    const action = resume ? "Resume auto-deploy" : "Land and deploy";
    return <ConfirmAction key={key} title={`Deploy to ${run.input.destination}?`} trigger={action + "…"}
      {...{action, variant, disabled}} submit={onError => act(command, onError)}>
      <p>{resume ? "Automatically land " : "Land "}
        {identified ? <><strong>{implementationLabel(candidate)}</strong> <code>{candidate.commit?.slice(0, 10)}</code></> : "a passing selection"}
        {branch && <> on <strong>{branch}</strong></>} and deploy it to <strong>{run.input.destination}</strong>.</p>
    </ConfirmAction>;
  }
  return <Button variant={variant} disabled={disabled} onClick={() => act(command)}>
    {command.kind === "select" && automatic ? `Select and land on ${branch}` : children}
  </Button>;
}

export function ImplementationDetails({ candidate, run, rule, decision, onClose, explain }) {
  const tasks = (candidate?.tasks || []).map(id => run.tasks?.find(t => t.id === id) || { id });
  const name = candidate ? implementationLabel(candidate) : "Selection";
  const description = candidate?.name;
  const showDescription = description && description !== name && description !== candidate.tasks?.join(" · ") &&
    !tasks.some(task => task.goal === description);
  const landed = decision?.state === "landed";
  const currentLanding = landed && decision === run.selection && run.state === "landed";
  const commit = currentLanding && run.detail ? run.detail : candidate?.commit;
  return <Dialog title={decision ? "Decision details" : "Implementation details"} placement="right" className="work-detail-dialog" onClose={onClose} onExplain={candidate ? () => explain("implementation", candidate.id) : undefined}>
    <div className="work-details">
      <section><h3>{name}</h3><div className="milestone-meta">
        {candidate && <Badge asChild variant="outline"><span className={`state ${candidate.state}`}>{candidate.state}</span></Badge>}
        {decision?.state && <span>{decision.state}</span>}
        {candidate?.commit && !landed && <code title={candidate.commit}>{candidate.commit.slice(0, 10)}</code>}
      </div>
      </section>
      {landed && <section><h3>Landing details</h3><dl className="settings-details">
        {commit && <><dt>Commit</dt><dd><code aria-label="Landed commit">{commit}</code></dd></>}
        {run.repo.Target && <><dt>Branch</dt><dd>{branchName(run.repo.Target)}</dd></>}
        {decision.landed_at && <><dt>Landed at</dt><dd><time dateTime={decision.landed_at}>{new Date(decision.landed_at).toLocaleString()}</time></dd></>}
        {currentLanding && run.started && decision.landed_at && <><dt>Time to land</dt><dd>{Math.round((Date.parse(decision.landed_at) - Date.parse(run.started)) / 1000).toLocaleString()} seconds</dd>
          <dt>Developer actions</dt><dd>{run.interventions || 0}</dd></>}
      </dl></section>}
      {decision?.reason && <section><h3>Why this decision?</h3><Markdown>{decision.reason}</Markdown></section>}
      {showDescription && <section><h3>Description</h3><Markdown>{description}</Markdown></section>}
      {candidate?.detail && <section><h3>Check result</h3><Markdown>{candidate.detail}</Markdown></section>}
      {tasks.length > 0 && <section><h3>Included milestones</h3><ul className="included-milestones">
        {tasks.map(t => <li key={t.id}><strong>{taskName(t.id)}</strong>
            {decision ? t.worker : t.goal && <Markdown>{t.goal}</Markdown>}</li>)}
      </ul></section>}
      {candidate?.parents?.length > 0 && <section><h3>Based on</h3><ul>{candidate.parents.map(id =>
        <li key={id}>{implementationLabel(run.candidates?.find(c => c.id === id))}</li>)}</ul></section>}
      {rule?.metrics?.some(m => candidate?.score?.[m.name]) && <section><h3>Measurements</h3><dl className="metric-details">
        {rule.metrics.filter(m => candidate.score[m.name]).map(m => {
          const score = candidate.score[m.name];
          return <div key={m.name}><dt>{m.name} ({m.unit})</dt>
            <dd>{score.value} · range {score.min}–{score.max} · {score.n} {score.n === 1 ? "sample" : "samples"}</dd></div>;
        })}
      </dl></section>}
    </div>
  </Dialog>;
}

export function ExperimentHelp() {
  const [open, setOpen] = useState(false);
  return <div className="implementation-help">
    <Button variant="outline" className="help-icon" aria-label="Help with experiment actions" title="Help with experiment actions" onClick={() => setOpen(true)}>?</Button>
    {open && <Dialog title="Experiment actions" placement="right" className="work-detail-dialog" onClose={() => setOpen(false)}>
      <dl className="experiment-glossary">
        <div><dt>Combine aspects</dt><dd>Choose a starting implementation and tell the coordinator what to reuse from others.</dd></div>
        <div><dt>Improve this version</dt><dd>Start from the landed version and tell the coordinator what to reuse from earlier implementations.</dd></div>
        <div><dt>Start another round</dt><dd>Set a new goal and use the current result as the baseline.</dd></div>
        <div><dt>Eval suite</dt><dd>See which checks must pass and how the run ranks implementations.</dd></div>
        <div><dt>Compare case results</dt><dd>Compare pass rates and inspect what each implementation returned.</dd></div>
        <div><dt>Give feedback</dt><dd>Report a missing case or share what happened after rollout.</dd></div>
      </dl>
    </Dialog>}
  </div>;
}

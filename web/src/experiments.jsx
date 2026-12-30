import { Inbox as InboxIcon } from "lucide-react";
import { captureRoute, changeRoute, useRoute } from "./navigation";
import { Card } from "./components/ui/card";
import { Badge } from "./components/ui/badge";
import { Disclosure } from "./disclosure";
import { Table, TableHeader, TableBody, TableRow, TableCell, TableHead } from "./components/ui/table";
import { Loading } from "./status.jsx";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Textarea } from "./components/ui/textarea";
import { NativeSelect } from "./components/ui/native-select";
import { NativeSelectOption } from "./components/ui/native-select";
import { Label } from "./components/ui/label";
import { Checkbox } from "./components/ui/checkbox";
import { DeliveryAction, ImplementationLink, ImplementationDetails, ExperimentHelp, implementationLabel } from "./implementation.jsx";
import { Fields } from "./evidence.jsx";
import { Markdown } from "./markdown.jsx";
import { ConfirmAction, Dialog } from "./dialog.jsx";
import { runTitle, activeInboxItem, inboxItems, suiteInUse, canPauseRelease } from "./run-summary.js";
import { MilestoneRetry } from "./milestone-retry";
import { messageLimitError } from "./conversation";
import React, { useEffect, useState } from "react";
import { RecipeEditor, branchName } from "./review.jsx";

const title = implementationLabel;
const number = (value) => new Intl.NumberFormat(undefined, { maximumSignificantDigits: 5 }).format(value);
const when = (value) => new Date(value).toLocaleString();
const rounds = (run) => [...new Set([run.round || 1, ...(run.candidates || []).map((c) => c.round || 1)])].sort((a, b) => a - b);

export function QuestionChoices({ choices, onChoose }) {
  if (!choices?.length) return null;
  return <div className="actions question-choices">{choices.map((choice, i) =>
    <Button variant="outline" key={i} type="button" onClick={() => onChoose(choice)}>{choice}</Button>)}</div>;
}

export function Inbox({ runs, act, open, busy }) {
  const route = useRoute();
  const history = route.history === "open";
  const setHistory = open => changeRoute({history:open ? "open" : null});
  const items = runs.filter(run => !route.project || (run.project || run.id) === route.project).flatMap(inboxItems);
  const active = items.filter(activeInboxItem);
  const past = items.filter(item => !activeInboxItem(item));
  const card = ({ run, issue, type }) => <InboxItem key={`${run.id}:${type}:${issue.id}:${issue.revision ?? 0}`}
    {...{ run, issue, type, act, open, busy }} />;
  return <section className="panel inbox-page">
    <h1 tabIndex={-1}>Needs you</h1>
    {route.project && <Button variant="outline" onClick={() => changeRoute({project:null})}>Show all projects</Button>}
    {active.length ? active.map(card) : <div className="empty-inbox"><InboxIcon aria-hidden="true"/><p>No open questions or blockers.</p></div>}
    {past.length > 0 && <><Button variant="outline" aria-expanded={history} onClick={() => setHistory(!history)}>{history ? "Hide history" : "Show history"}</Button>
      {history && <section aria-label="Inbox history">{past.map(card)}</section>}</>}
  </section>;
}

function InboxItem({ run, issue, type, act, open, busy }) {
  const [answer, setAnswer] = useState("");
  const limitError = messageLimitError(answer);
  const errorId = React.useId();
  const resolved = type === "question" && issue.state !== "open";
  const host = type === "question" && issue.source === "host-verification" && issue.scope;
  const dismiss = <Button variant="outline" type="button" disabled={busy} onClick={() => act(run, {
    kind: issue.inbox_dismissed ? "restore-issue" : "dismiss-issue", task: issue.id, text: type,
  })}>{issue.inbox_dismissed ? "Restore to inbox" : "Dismiss"}</Button>;
  return <article className="row">
    <Button variant="outline" className="text-button" onClick={() => open(run.id)}>{runTitle(run)}</Button>
    {type === "question" ? <>
      <h2>{issue.text}</h2>
      {host && <><p>Approval runs these commands once under your local account in a clean checkout of <code>{host.commit}</code>.</p>
        <pre>{host.recipe.checks.map(argv => JSON.stringify(argv)).join("\n")}</pre></>}
      {host && !resolved ? <div className="actions">
        <Button disabled={busy} onClick={() => act(run, {kind:"approve-host-verification", task:issue.id, candidate:host.candidate, scope:host})}>Approve one host run</Button>
        <Button variant="outline" disabled={busy} onClick={() => act(run, {kind:"answer-inbox", task:issue.id, text:"Decline"})}>Decline</Button>
      </div> : resolved ? <Markdown>{issue.answer || issue.state}</Markdown> : <form onSubmit={async event => {
        event.preventDefault();
        if (!limitError && answer.trim() && !busy && await act(run, {kind: "answer-inbox", task: issue.id, text: answer})) setAnswer("");
      }}>
        <QuestionChoices choices={issue.choices} onChoose={setAnswer} />
        <Label>Answer<Textarea required value={answer} onChange={event => setAnswer(event.target.value)}
          aria-invalid={!!limitError} aria-describedby={limitError ? errorId : undefined}/></Label>
        {limitError && <p id={errorId} className="notice error" role="alert">{limitError}</p>}
        {issue.tasks?.length > 0 && <p>Milestones waiting for an answer · {issue.tasks.join(", ")}</p>}
        {issue.blocking && <p className="muted">Answer to unblock the run.</p>}
        <div className="actions"><Button variant="default" className="primary" disabled={busy || !answer.trim() || !!limitError}>Send answer</Button>{dismiss}</div>
      </form>}
    </> : <>
      <h2>{issue.title || issue.id}</h2><p>Blocked · {issue.worker}</p>
      {issue.finding && <Markdown>{issue.finding}</Markdown>}
      <div className="actions">
        <MilestoneRetry run={run} task={issue} busy={busy} act={(body, onError) => act(run, body, onError)}/>{dismiss}
      </div>
    </>}
  </article>;
}

function ScorePlot({ values, metric, xMetric, yLimit, xLimit }) {
  const [point, setPoint] = useState(null);
  const isTradeoff = Boolean(xMetric);
  const published = values.filter((point) => point.y !== undefined && point.x !== undefined);
  if (!published.length) return <p>{isTradeoff ? "No implementations have measurements for both metrics." : "No measurements for this metric yet."}</p>;
  const range = (values) => [Math.min(...values), Math.max(...values)];
  const [xmin, xmax] = range([...published.map((p) => p.x), ...(xLimit === undefined ? [] : [xLimit])]);
  const [ymin, ymax] = range([...published.flatMap((p) => [p.min ?? p.y, p.max ?? p.y]), ...(yLimit === undefined ? [] : [yLimit])]);
  const x = (value) => 15 + 75 * (xmax === xmin ? .5 : (value - xmin) / (xmax - xmin));
  const y = (value) => 12 + 76 * (ymax === ymin ? .5 : (value - ymin) / (ymax - ymin));
  const active = published[point];
  return <figure className="plot">
    <figcaption>{metric} {isTradeoff ? "by " + xMetric : "across rounds"}</figcaption>
    <div className="plot-area">
      <span className="chart-high" style={{ bottom: y(ymax) + "%" }}>{number(ymax)}</span>
      {ymin !== ymax && <span className="chart-low" style={{ bottom: y(ymin) + "%" }}>{number(ymin)}</span>}
      {yLimit !== undefined && <span className="limit horizontal" style={{ bottom: y(yLimit) + "%" }} title={`Limit ${number(yLimit)}`} />}
      {xLimit !== undefined && <span className="limit vertical" style={{ left: x(xLimit) + "%" }} title={`Limit ${number(xLimit)}`} />}
      {published.map((entry, j) => <React.Fragment key={entry.id}>
        {entry.min !== undefined && entry.max !== entry.min &&
          <span className="spread" style={{ left: x(entry.x) + "%", bottom: y(entry.min) + "%", height: (y(entry.max) - y(entry.min)) + "%" }} />}
        <Button variant="outline" type="button" className={`point ${entry.kind || ""}`}
          style={{ left: x(entry.x) + "%", bottom: y(entry.y) + "%" }}
          aria-label={`${entry.name}, ${number(entry.y)} ${metric}`}
          aria-describedby={isTradeoff ? `point-${entry.id}-x` : undefined}
          onPointerEnter={() => setPoint(j)} onFocus={() => setPoint(j)} onClick={() => setPoint(j)} />
        {isTradeoff && <span className="visually-hidden" id={`point-${entry.id}-x`}>{number(entry.x)} {xMetric}</span>}
      </React.Fragment>)}
      <span className="axis-min" style={{ left: x(xmin) + "%" }}>{number(xmin)}</span>
      {xmin !== xmax && <span className="axis-max" style={{ left: x(xmax) + "%" }}>{number(xmax)}</span>}
    </div>
    <p className="plot-reading" aria-live="polite">{active && <>{active.name} · {number(active.y)}{xMetric && ` · ${number(active.x)} ${xMetric}`}{active.n > 0 && ` · ${active.n} samples`}</>}</p>
    {(xLimit !== undefined || yLimit !== undefined) && <p className="plot-limit">Limits {xLimit !== undefined && `${xMetric} ${number(xLimit)} `}{yLimit !== undefined && `${metric} ${number(yLimit)}`}</p>}
  </figure>;
}

function Charts({ run, candidates, rule, policy, includeSuperseded }) {
  const metrics = rule?.metrics || [];
  const [chosen, setChosen] = useState("");
  const [second, setSecond] = useState("");
  const y = metrics.find((m) => m.name === chosen) || metrics.find((m) => m.name === rule?.objective);
  const x = metrics.find((m) => m.name === second && m !== y) || metrics.find((m) => m !== y);
  if (!y) return null;
  const label = (m) => `${m.name} (${m.unit})`;
  const history = (run.candidates || []).filter((c) => (c.policy || 0) === policy && (includeSuperseded || c.state !== "superseded"));
  const showHistory = !x || new Set(history.filter((c) => c.score?.[y.name]).map((c) => c.round)).size > 1;
  return <Card asChild><section className="charts-card" aria-labelledby="metrics-heading">
    <h3 id="metrics-heading">Measurements</h3>
    <div className="actions chart-controls">
      <Label>Metric<NativeSelect value={y.name} onChange={(event) => setChosen(event.target.value)}>{metrics.map((m) => <NativeSelectOption key={m.name} value={m.name}>{label(m)}</NativeSelectOption>)}</NativeSelect></Label>
      {x && <Label>Compare with<NativeSelect value={x.name} onChange={(event) => setSecond(event.target.value)}>{metrics.filter((m) => m !== y).map((m) => <NativeSelectOption key={m.name} value={m.name}>{label(m)}</NativeSelectOption>)}</NativeSelect></Label>}
    </div>
    <div className="charts">
      {showHistory && <ScorePlot metric={label(y)} values={history.map((c) => ({ id: c.id, name: title(c), x: c.round, y: c.score?.[y.name]?.value, kind: c.baseline ? "baseline" : c.id === run.selection?.candidate ? "winner" : "", ...c.score?.[y.name] }))} />}
      {x && <ScorePlot xMetric={label(x)} metric={label(y)} yLimit={rule.limits?.[y.name]} xLimit={rule.limits?.[x.name]}
        values={candidates.map((c) => ({ id: c.id, name: title(c), x: c.score?.[x.name]?.value, y: c.score?.[y.name]?.value, kind: c.baseline ? "baseline" : c.id === run.selection?.candidate ? "winner" : "", ...c.score?.[y.name] }))} />}
    </div>
  </section></Card>;
}

function Cases({ run, candidates, api }) {
  const [reports, setReports] = useState(null);
  const [filter, setFilter] = useState("All cases");
  const withEvidence = candidates.filter((c) => c.evidence);
  const [failed, setFailed] = useState(0);
  const [loading, setLoading] = useState(false);
  const load = async () => {
    if (loading) return;
    setLoading(true);
    try {
      const results = await Promise.allSettled(withEvidence.map(async (c) =>
        [c, await api("/runs/" + run.id + "/evidence/" + c.id)]));
      const available = results.filter((result) => result.status === "fulfilled");
      setReports(available.map((result) => result.value));
      setFailed(results.length - available.length);
    } finally {
      setLoading(false);
    }
  };
  if (!withEvidence.length) return null;
  const loadingStatus = loading && <Loading top>Loading case results…</Loading>;
  if (!reports) return <>{loadingStatus}<Button variant="outline" disabled={loading} onClick={load}>{loading ? "Loading case results…" : "Compare case results"}</Button></>;
  const keys = [...new Set(reports.flatMap(([, report]) => (report.samples || []).map((s) => s.case)))];
  const rows = keys.map((name) => {
    const cells = reports.map(([, report]) => (report.samples || []).filter((s) => s.case === name));
    const rate = (samples) => samples.length && samples.every((s) => s.state !== "error")
      ? samples.filter((s) => s.state === "pass").length / samples.length : null;
    const baseIndex = reports.findIndex(([c]) => c.baseline);
    const baseline = cells[baseIndex] ? rate(cells[baseIndex]) : null;
    const regressed = baseline !== null && cells.some((cell) => rate(cell) !== null && rate(cell) < baseline);
    const improved = baseline !== null && cells.some((cell) => rate(cell) !== null && rate(cell) > baseline);
    return { name, cells, regressed, improved };
  });
  const filtered = rows.filter(({ regressed, improved }) => filter === "All cases" || (filter === "Regressions" ? regressed : improved));
  return <Card asChild><section className="form-card">
    <h3>Case results</h3>
    {loadingStatus}
    {failed > 0 && <div className="notice">
      <p role="status">Couldn’t load case results for {failed} {failed === 1 ? "implementation" : "implementations"}.</p>
      <Button variant="outline" disabled={loading} onClick={load}>Reload case results</Button>
    </div>}
    {keys.length > 0 && <Label>Show<NativeSelect value={filter} onChange={(event) => setFilter(event.target.value)}>
      <NativeSelectOption>All cases</NativeSelectOption><NativeSelectOption>Improvements</NativeSelectOption><NativeSelectOption>Regressions</NativeSelectOption>
    </NativeSelect></Label>}
    {!filtered.length && <p>{filter === "All cases" ? "No case samples in the loaded results." : `No ${filter.toLowerCase()} in the loaded results.`}</p>}
    {filtered.length > 0 && <div className="table-scroll" tabIndex={0} role="region" aria-label="Case comparison">
      <Table><TableHeader><TableRow><TableHead scope="col">Case</TableHead>{reports.map(([c]) => <TableHead scope="col" key={c.id}>{title(c)}</TableHead>)}</TableRow></TableHeader>
        <TableBody>{filtered.map(({ name, cells }) => <TableRow key={name}><TableHead scope="row">{name}</TableHead>{cells.map((samples, i) =>
            <TableCell key={reports[i][0].id}>{samples.length ? <Disclosure title={<>{samples.filter((s) => s.state === "pass").length}/{samples.length} passed</>}>
              {samples.map((s) => <div key={s.number}><strong>Sample {s.number} · {s.state}</strong>
                {s.observed && <p>{s.observed}</p>}{s.error && <p>{s.error}</p>}
                {s.expected != null && <div><strong>Expected</strong><Fields value={s.expected} /></div>}
                {Object.entries(s.values || {}).map(([metric, value]) => <p key={metric}>{metric} · {number(value)}</p>)}</div>)}
            </Disclosure> : "No samples"}</TableCell>)}</TableRow>)}</TableBody></Table>
    </div>}
  </section></Card>;
}

function ProjectRecords({ kind, run, api, openRun, onClose }) {
  const cases = kind === "cases";
  const [entries, setEntries] = useState([]);
  const [next, setNext] = useState(null);
  const [request, setRequest] = useState({ before: null });
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    const query = request.before ? "?before=" + request.before : "";
    setLoading(true);
    setError("");
    api(`/runs/${run.id}/${kind}${query}`, undefined, controller.signal).then(batch => {
      if (controller.signal.aborted) return;
      setEntries(current => request.before ? [...current, ...batch] : batch);
      setNext(batch.length === (cases ? 100 : 20) ? batch.at(-1).cursor : null);
    }).catch(problem => {
      if (!controller.signal.aborted) setError(problem.message);
    }).finally(() => {
      if (!controller.signal.aborted) setLoading(false);
    });
    return () => controller.abort();
  }, [api, run.id, kind, cases, request]);

  return <Dialog title={cases ? "Project eval cases" : "Project run history"} onClose={onClose}>
    {loading && <Loading>{cases ? "Loading cases…" : "Loading project runs…"}</Loading>}
    {error && <><p role="alert" className="notice error">{error}</p>
      <Button variant="outline" onClick={() => setRequest({ before: request.before })}>{cases ? "Reload cases" : "Reload project runs"}</Button></>}
    {cases && !loading && !error && !entries.length && <p>This project has no saved evaluation cases.</p>}
    {cases ? entries.map(entry => <article className="row" key={entry.cursor}><strong>{entry.scenario}</strong>
      <p>Expected · {entry.expected}</p><Markdown>{entry.why}</Markdown><small>{entry.active ? "Active in this suite" : entry.state} · Revision {entry.revision} · {entry.author}</small></article>) :
      <ul>{entries.map(entry => <li key={entry.id}><Button variant="outline" disabled={entry.id === run.id}
        onClick={() => openRun(entry.id)}>{runTitle(entry)} · {entry.state}</Button></li>)}</ul>}
    {next && !error && <Button variant="outline" disabled={loading} onClick={() => setRequest({ before: next })}>
      {cases ? "Load older revisions" : "Load older runs"}</Button>}
  </Dialog>;
}

function SelectionControls({ run, act, busy, candidates, selected, winner, children }) {
  const [choice, setChoice] = useState("");
  const [target, setTarget] = useState("");
  const eligible = candidates.filter(c => !c.baseline && c.state === "passed" && c.eligible !== false);
  const pending = eligible.find(c => c.id === choice && c.id !== selected?.candidate);
  const manual = !run.input.delivery || run.input.delivery === "review" || run.held || !run.repo.Target;
  const canLand = !pending && manual && winner?.eligible && !winner.baseline &&
    ["selected", "recommended"].includes(selected?.state);
  const blocked = run.suite_proposal || (run.inbox || []).some(q => q.state === "open" && q.blocking &&
    (!q.tasks?.length || q.tasks.some(task => winner?.tasks?.includes(task))));
  return <div className="selection-controls">
    <Label>Selected implementation<NativeSelect value={pending?.id || selected?.candidate || ""} disabled={busy}
      onChange={event => setChoice(event.target.value)}>
      <NativeSelectOption value="" disabled>Choose an implementation</NativeSelectOption>
      {eligible.map(c => <NativeSelectOption key={c.id} value={c.id}>{title(c)}</NativeSelectOption>)}
    </NativeSelect></Label>
    {pending ? <>
      <DeliveryAction {...{run, act}} candidate={pending} command={{kind:"select",candidate:pending.id}} disabled={busy}>
        Select implementation
      </DeliveryAction>
      <Button variant="ghost" disabled={busy} onClick={() => setChoice("")}>Cancel selection</Button>
    </> : <>
      {canLand && <>
        {!run.repo.Target && <Label>Target branch<Input value={target} onChange={event => setTarget(event.target.value)} /></Label>}
        <DeliveryAction {...{run, act}} candidate={winner} command={{kind:"land",candidate:winner.id,text:target}}
          disabled={busy || !!blocked || (!run.repo.Target && !target.trim())}>
          {run.repo.Target ? `Land selected on ${branchName(run.repo.Target)}` : "Land selected implementation"}
        </DeliveryAction>
      </>}
      {!(selected?.state === "baseline" && selected.override) && <Button variant="outline" disabled={busy} onClick={() => act({ kind: "keep-baseline" })}>Keep current version</Button>}
      {children}
    </>}
  </div>;
}

export function Experiment({ active, run, act, perform, api, busy, openRun, explain }) {
  const [base, setBase] = useState("");
  const [donors, setDonors] = useState([]);
  const [goal, setGoal] = useState("");
  const [mode, setMode] = useState("");
  const [feedback, setFeedback] = useState("");
  const [sendingFeedback, setSendingFeedback] = useState(false);
  const [rollout, setRollout] = useState(false);
  const [detailError, setDetailError] = useState("");
  const feedbackError = messageLimitError(feedback);
  const goalError = messageLimitError(goal);
  const route = useRoute();
  const detail = active ? route.detail : "";
  useEffect(() => { setDetailError(""); }, [detail]);
  const setDetail = detail => changeRoute({detail});
  async function saveDetail(command, onSaved) {
    const stillHere = captureRoute();
    setDetailError("");
    const saved = await act(command, setDetailError);
    if (saved && stillHere()) {
      onSaved?.();
      setDetail("");
    }
    return saved;
  }
  const [ab, setAB] = useState({});
  const inspected = active && route.candidate;
  const setInspected = candidate => changeRoute({candidate});
  const round = Number(route.round) || 0;
  const policy = route.policy == null ? null : Number(route.policy);
  const visibleRound = round || run.round || 1;
  const all = run.candidates || [];
  const period = all.filter((c) => (c.round || 1) === visibleRound);
  const policies = [...new Set(period.map((c) => c.policy || 0))].sort((a, b) => a - b);
  const latestPolicy = policies.includes(policy) && policy !== null ? policy : policies.at(-1) ?? (visibleRound === (run.round || 1) ? run.policy || 0 : 0);
  const candidates = period.filter((c) => (c.policy || 0) === latestPolicy);
  const ballots = (run.preferences || []).filter(p => (p.round || 1) === visibleRound && (p.policy || 0) === latestPolicy);
  const votes = ballots.filter(p => typeof p.agreement === "boolean");
  const implemented = all.filter((c) => c.commit && !c.baseline);
  const current = candidates.filter((c) => c.commit && !c.baseline);
  const previewable = current.filter((c) => (c.round ? c.preview : run.input.recipe.preview)?.length);
  const isCurrent = visibleRound === (run.round || 1) && latestPolicy === (run.policy || 0);
  const matchesView = (selection) => (selection?.round || 1) === visibleRound && (selection?.policy || 0) === latestPolicy;
  const selected = isCurrent ? run.selection : run.past_selections?.findLast(matchesView);
  const winner = selected?.state === "baseline" ? candidates.findLast((c) => c.baseline) :
    candidates.find((c) => c.id === (selected?.candidate || selected?.recommended));
  const canDecide = isCurrent && run.state === "review" && !run.combination && !run.landing;
  const rule = run.policies?.find((entry) => entry.revision === latestPolicy)?.rule ||
    (latestPolicy === run.policy ? run.input.recipe.rule : null);
  const evalRunning = suiteInUse(run);
  const canUpdateSuite = !run.landing && !run.combination && !evalRunning && (
    ["working", "evaluating", "review", "blocked", "repairing", "budget"].includes(run.state) ||
    (run.state === "stopped" && !["landed", "planning", "question", "checks"].includes(run.stopped_from))
  );
  const headline = winner && title(winner);
  const inspectedCandidate = all.find(c => c.id === inspected);
  const visibleCandidates = candidates.filter(c => c.state !== "superseded");
  const automation = active && isCurrent && !run.landing && run.state !== "landed" &&
    ["auto", "deploy"].includes(run.input.delivery) && (
      run.held ? <DeliveryAction {...{run, act}} candidate={winner} command={{kind:"unhold"}} disabled={busy || !!run.combination}>Resume auto-land</DeliveryAction>
        : <Button variant="outline" disabled={busy || !!run.combination} onClick={() => act({kind:"hold"})}>Hold auto-land</Button>
    );
  return <section className="experiment">
    <h2 className="visually-hidden">Experiment</h2>
    {isCurrent && run.round_goal && <div className="round-goal"><Markdown>{run.round_goal}</Markdown></div>}
    {selected && <div role="group" aria-label="Experiment decision" className="experiment-decision">
      <Badge variant="outline" className={`state ${selected.state}`}>{selected.state === "landed" ? "Landed" : selected.state === "selected" ? "Selected" :
        selected.state === "recommended" ? "Recommended" : selected.state === "baseline" ? "Keeping the baseline" : "Awaiting a decision"}</Badge>
      {winner && (selected.state === "landed" && run.implementation_ids?.includes(winner.id)
        ? <ImplementationLink run={run} candidate={winner.id}>{headline} · View implementation</ImplementationLink>
        : <strong>{headline}</strong>)}
      <Button variant="ghost" onClick={() => setDetail("decision")}>View decision details</Button>
      {detail === "decision" && <ImplementationDetails candidate={winner} decision={selected} {...{run, rule, explain}} onClose={() => setDetail("")} />}
    </div>}
    {run.observer_error && <div role="status"><p>{run.observer_error}</p><Button variant="outline" disabled={busy} onClick={() => act({ kind: "retry-coordinator" })}>Retry coordinator review</Button></div>}
    {run.combination && <div role="status"><p>Waiting for the coordinator’s plan to combine the implementations.</p>
      <Button variant="outline" disabled={busy} onClick={() => act({ kind: "cancel-combination" })}>Cancel request</Button></div>}
    {rounds(run).length > 1 && <Label>Round<NativeSelect value={visibleRound} onChange={(event) => { changeRoute({round:event.target.value,policy:null,candidate:null}); setMode(""); }}>{rounds(run).map((r) => <NativeSelectOption key={r}>{r}</NativeSelectOption>)}</NativeSelect></Label>}
    {candidates.length > 0 ? <>
      {policies.length > 1 ? <Label>Suite revision<NativeSelect value={latestPolicy} onChange={(event) => { changeRoute({policy:event.target.value,candidate:null}); setMode(""); }}>
        {policies.map((entry) => <NativeSelectOption key={entry}>{entry}</NativeSelectOption>)}</NativeSelect></Label> :
        run.policies?.length > 1 && <p>Suite revision {latestPolicy}</p>}
      {active && canDecide && <SelectionControls
        key={JSON.stringify([visibleRound, latestPolicy, selected?.state, selected?.candidate])}
        {...{run, act, busy, candidates, selected, winner}}>{automation}</SelectionControls>}
      <Charts {...{ run, rule }} candidates={visibleCandidates} policy={latestPolicy} />
      {inspectedCandidate && <ImplementationDetails candidate={inspectedCandidate} {...{run, rule, explain}} onClose={() => setInspected("")} />}
    </> : <p>No results yet for this round and set of checks.</p>}
    {automation && (!canDecide || !candidates.length) && <div className="actions">{automation}</div>}
    <div className="experiment-next"><header className="experiment-next-heading"><h3>Next steps</h3><ExperimentHelp /></header><div className="actions">
      <Button variant="outline" onClick={() => setDetail("feedback")}>Give feedback</Button>
      {isCurrent && implemented.length > 1 && (canDecide || run.state === "landed") &&
        <Button variant="outline" className={run.state === "landed" ? "primary" : undefined} aria-expanded={mode === "combine"} disabled={busy || !!run.combination} onClick={() => { setBase((!winner?.baseline && winner?.id) || current[0]?.id || ""); setDonors([]); setMode(mode === "combine" ? "" : "combine"); }}>
          {run.state === "landed" ? "Improve this version" : "Combine aspects"}
        </Button>}
      {canDecide && run.input.recipe.rubric && previewable.length > 1 &&
        <Button variant="outline" onClick={() => { setBase(previewable[0].id); setDonors([previewable[1].id]); setMode("blind"); }}>Blind review</Button>}
      {isCurrent && (canDecide || run.state === "landed") &&
        <Button variant="outline" aria-expanded={mode === "next"} disabled={busy} onClick={() => { setMode(mode === "next" ? "" : "next"); setGoal(""); }}>Start another round</Button>}
    </div></div>
    {canDecide && run.input.recipe.rubric && <p>Review criteria · {run.input.recipe.rubric}</p>}
    {isCurrent && mode === "next" && <form className="answer" onSubmit={(event) => {
      event.preventDefault();
      if (!goalError && !busy && goal.trim()) act({ kind: "new-round", text: goal.trim() }).then((ok) => { if (ok) setMode(""); });
    }}>
      <Label>What should the team test next?<Textarea required value={goal} onChange={(event) => setGoal(event.target.value)}
        aria-invalid={!!goalError} aria-describedby={goalError ? "goal-error" : undefined}/></Label>
      {goalError && <p className="notice error" id="goal-error" role="alert">{goalError}</p>}
      <Button variant="default" className="primary" disabled={busy || !goal.trim() || !!goalError}>Start round</Button>
    </form>}
    {isCurrent && (mode === "combine" || mode === "blind") ? <form className="answer" onSubmit={(event) => {
      event.preventDefault();
      if (busy || (mode === "combine" && (!goal.trim() || goalError))) return;
      act({ kind: mode === "combine" ? "combine" : "blind-review", candidate: base, donors, text: goal }).then((ok) => { if (ok) setMode(""); });
    }}>
      <Label>Start from<NativeSelect required value={base} disabled={run.state === "landed"} onChange={(event) => {
        setBase(event.target.value); setDonors(donors.filter((d) => d !== event.target.value));
      }}><NativeSelectOption value="">Choose implementation</NativeSelectOption>{(mode === "blind" ? previewable : implemented).map((c) => <NativeSelectOption key={c.id} value={c.id}>{title(c)}</NativeSelectOption>)}</NativeSelect></Label>
      <fieldset><legend>{mode === "combine" ? "Reuse parts from" : "Compare against"}</legend>
        {(mode === "blind" ? previewable : implemented).filter((c) => c.id !== base).map((c) => <Label key={c.id} className="checkbox">
          <Input type={mode === "combine" ? "checkbox" : "radio"} name="donors" checked={donors.includes(c.id)} onChange={(event) =>
            setDonors(mode === "blind" ? [c.id] : event.target.checked ? [...donors, c.id] : donors.filter((id) => id !== c.id))} />{title(c)}</Label>)}
      </fieldset>
      {mode === "combine" && <><Label>What should the coordinator keep or change?<Textarea required value={goal} onChange={(event) => setGoal(event.target.value)}
        aria-invalid={!!goalError} aria-describedby={goalError ? "goal-error" : undefined}/></Label>
        {goalError && <p className="notice error" id="goal-error" role="alert">{goalError}</p>}</>}
      <Button variant="default" className="primary" disabled={busy || !base || !donors.length || mode === "combine" && (!goal.trim() || !!goalError)}>{mode === "combine" ? "Build combination" : "Start review"}</Button>
      <Button variant="outline" type="button" onClick={() => setMode("")}>Cancel</Button>
    </form> : null}
    {candidates.length > 0 &&
      <div><Cases key={candidates.map((c) => c.id + c.evidence).join(":")} {...{ run, candidates, api, perform }} /></div>}
    {votes.length > 0 && <p>{votes.filter((p) => p.agreement).length} of {votes.length} blind preferences agreed with the measured recommendation.</p>}
    {ballots.map((p) => <article className="row" key={p.id}>
      <h3>Blind review</h3><p>{p.rubric}</p>
      {p.choice ? <p>{p.choice === "tie" || p.choice === "skip" ? p.choice : title(all.find((c) => c.id === p[p.choice])) + " preferred"}</p> :
        !isCurrent ? <p>Review closed without a vote.</p> : <><div className="actions">{["a", "b"].map((side) => {
          const key = p.id + side;
          return ab[key] ? <a key={side} href={ab[key]} target="_blank" rel="noreferrer">Open {side.toUpperCase()}</a> :
            <Button variant="outline" disabled={busy} key={side} onClick={() => perform(async () => {
              const { url } = await api(`/runs/${run.id}/blind/${p.id}/${side}`, {});
              setAB((current) => ({ ...current, [key]: url }));
            })}>Load {side.toUpperCase()}</Button>;
        })}</div>
        <div className="actions">{[["left", "Prefer A"], ["right", "Prefer B"], ["tie", "Tie"], ["skip", "Skip"]].map(([value, label]) =>
          <Button variant="outline" key={value} disabled={busy} onClick={() => act({ kind: "vote", task: p.id, text: value })}>{label}</Button>)}</div></>}
    </article>)}
    <Disclosure className="experiment-library" title="Evaluation tools"><div className="actions">
      <Button variant="outline" onClick={() => setDetail("suite")}>Eval suite</Button>
      <Button variant="outline" onClick={() => { setDetail("cases"); }}>Project eval cases</Button>
      <Button variant="outline" onClick={() => { setDetail("history"); }}>Project run history</Button>
    </div></Disclosure>
    {detail === "suite" && <Dialog title="Eval suite" onClose={() => setDetail("")}>
      {detailError && <p className="notice error" role="alert">{detailError}</p>}
      {evalRunning && <p>Wait for the current evaluation to finish before saving changes.</p>}
      <RecipeEditor key={run.policy} recipe={run.suite_proposal || run.input.recipe || {}} label="Suite" submitLabel="Save suite"
        busy={busy || !canUpdateSuite}
        onSave={recipe => saveDetail({ kind: "update-suite", recipe })} />
    </Dialog>}
    {(detail === "cases" || detail === "history") &&
      <ProjectRecords key={detail} kind={detail} {...{run, api, openRun}} onClose={() => setDetail("")} />}
    {detail === "feedback" && <Dialog title="Give feedback" onClose={() => setDetail("")}><form className="experiment-feedback" onSubmit={(event) => {
      event.preventDefault();
      if (feedbackError || busy || !feedback.trim()) return;
      setSendingFeedback(true);
      saveDetail(
        { kind: "feedback", text: feedback, candidate: winner?.id, task: rollout ? "rollout" : "" },
        () => { setFeedback(""); setRollout(false); },
      ).finally(() => setSendingFeedback(false));
    }}>
      <p>Describe a case the checks missed or a result you saw after rollout.</p>
      <Label>Feedback for the coordinator<Textarea value={feedback} readOnly={sendingFeedback}
        aria-invalid={!!feedbackError} aria-describedby={feedbackError || detailError ? "feedback-error" : undefined}
        onChange={(event) => { setFeedback(event.target.value); setDetailError(""); }} /></Label>
      {(feedbackError || detailError) && <p id="feedback-error" className="notice error" role="alert">{feedbackError || detailError}</p>}
      <Label className="checkbox"><Checkbox disabled={sendingFeedback} checked={rollout} onCheckedChange={setRollout} />From a live rollout</Label>
      <Button type="submit" disabled={!feedback.trim() || !!feedbackError || busy}>Send feedback</Button>
    </form></Dialog>}
  </section>;
}

const releaseLabels = {
  queued: "Queued", building: "Building artifact", built: "Artifact verified", "reading-baseline": "Checking destination",
  staged: "Ready to deploy", deploying: "Deploying", verify: "Awaiting live check", verifying: "Checking live artifact",
  "needs-rollback": "Rollback needed", "rolling-back": "Rolling back", "verify-rollback": "Awaiting rollback check",
  "checking-rollback": "Checking rollback", uncertain: "Needs live check", reconcile: "Awaiting live check",
  reconciling: "Checking live state", deployed: "Live and healthy", failed: "Failed", "rolled-back": "Rolled back",
  superseded: "Superseded", cancelled: "Canceled",
};

export function ReleaseList({ run, act, busy }) {
  if (!run.releases?.length) return null;
  return <section>
    <h2>Releases</h2>
    {run.releases.map((release) => {
      const running = (run.turns || []).some((t) => t.state === "running" && t.role === "release" && t.task === release.id);
      return <article key={release.id} className="row">
        <header><strong>{release.destination}</strong><Badge asChild variant="outline"><span className={`state ${release.state === "deployed" ? "passed" : release.state === "failed" ? "failed" : release.state === "uncertain" || release.held ? "question" : ""}`}>
          {release.held ? "On hold" : releaseLabels[release.state] || release.state}
        </span></Badge></header>
        <p><code>{release.commit}</code></p>
        {release.digest && <p>Artifact <code>{release.digest}</code></p>}
        {release.observed && <p>Live artifact <code>{release.observed}</code></p>}
        {release.detail && <p>{release.detail}</p>}
        {release.at && <p>{when(release.at)}</p>}
        <div className="actions">
          {canPauseRelease(release) && (release.held ?
            <ConfirmAction key={release.commit} variant="outline" disabled={busy} trigger="Resume release…"
              title={`Resume release to ${release.destination}?`} action="Resume release"
              submit={onError => act({kind:"resume-release", task:release.id}, onError)}>
              <p>Resuming allows Pantheon to deploy <code>{release.commit.slice(0, 10)}</code> to <strong>{release.destination}</strong>.</p>
            </ConfirmAction> :
            <Button variant="outline" disabled={busy} onClick={() => act({ kind:"hold-release", task:release.id })}>Hold release</Button>
          )}
          {!running && ["queued", "built", "staged"].includes(release.state) &&
            <Button variant="outline" disabled={busy} onClick={() => act({ kind: "cancel-release", task: release.id })}>Cancel release</Button>}
          {release.state === "uncertain" && <Button variant="outline" disabled={busy} onClick={() => act({ kind: "reconcile-release", task: release.id })}>Check live state</Button>}
        </div>
      </article>;
    })}
  </section>;
}

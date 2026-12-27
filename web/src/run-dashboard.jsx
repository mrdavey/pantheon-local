import React from "react";
import { Activity, ArrowRight, ArrowUpRight, ChartNoAxesCombined, FlaskConical, ListTree, MessageSquare, MessagesSquare, PackageCheck, Users } from "lucide-react";
import { Button } from "./components/ui/button";
import { Card } from "./components/ui/card";
import { Progress } from "./components/ui/progress";
import { activityRoles } from "./activity-log";
import { implementationLabel } from "./implementation";
import { runDestination } from "./navigation";
import { RouteLink } from "./route-link";
import { SettledTokenDetails, TokenTrend } from "./metrics";
import { useRunMetrics } from "./run-metrics-data";
import { useRunPage } from "./run-page";
import { formatDuration } from "./duration";
import { shortSummary } from "./run-summary";
import { coordinatorStatus, Loading, Status } from "./status";
import "./run-dashboard.css";

function DashboardCard({ run, tab, title, icon: Icon, children, onNavigate, feed = false }) {
  return <Card asChild><section className={`dashboard-card dashboard-${tab}${feed ? " dashboard-feed" : ""}`} aria-label={title}>
    <h2><RouteLink reset values={runDestination(run.id, tab)} aria-label={`Open ${title}`} onNavigate={onNavigate}>
      <Icon aria-hidden="true"/>{title}<ArrowUpRight aria-hidden="true"/>
    </RouteLink></h2>
    {children}
  </section></Card>;
}

function Entries({ run, tab, rows, title, onNavigate }) {
  if (!rows.length) return null;
  const target = runDestination(run.id, tab);
  return <ul className="dashboard-entries">
    {rows.slice(0, 20).map(({ id, details, text, by, state }) => <li key={id}>
      <RouteLink reset values={{...target, ...details}} onNavigate={onNavigate}>
        <span>{by && <small>{by}</small>}{text}</span>{state && <Status state={state}/>}
      </RouteLink>
    </li>)}
    <li><RouteLink reset values={target} onNavigate={onNavigate} aria-label={`See all ${title}`}>See all <ArrowUpRight aria-hidden="true"/></RouteLink></li>
  </ul>;
}

function RecentFeed({ api, path, revision, field, empty, toRow, ...list }) {
  const { data, error, retry } = useRunPage(api, path, revision);
  const page = data?.[field];
  if (error) return <p role="status">{error} <Button size="sm" variant="outline" onClick={retry}>Try again</Button></p>;
  if (!page) return <Loading>Loading recent entries…</Loading>;
  return page.length ? <Entries {...list} rows={page.map(toRow)}/> : <p>{empty}</p>;
}

function DashboardMetrics({ run, api, working }) {
  const { data, error, bounds, retryMetrics } = useRunMetrics(run, api);
  return <>
    <dl className="dashboard-metrics">
      <div><dt>Settled tokens</dt><dd>{run.tokens?.toLocaleString() ?? "—"}</dd></div>
      <div><dt>Elapsed</dt><dd>{data ? formatDuration(bounds.end - bounds.first) : "—"}</dd></div>
      <div><dt>Agents working</dt><dd>{working}</dd></div>
    </dl>
    {error ? <p role="status">{error} <Button size="sm" variant="outline" onClick={retryMetrics}>Reload usage</Button></p>
      : data ? <><SettledTokenDetails data={data}/><TokenTrend turns={data.turns} start={bounds.usageStart} end={bounds.usageEnd}/></>
      : <Loading>Loading metrics…</Loading>}
  </>;
}

const priority = { blocked: 0, question: 0, interrupted: 0, running: 1, pending: 2, committed: 3 };

export function RunDashboard({ run, api, implementations, onOpenChat }) {
  const path = "/runs/" + run.id;
  const tasks = (run.tasks || []).slice(run.task_start || 0).filter(t => !["superseded", "abandoned"].includes(t.state));
  const finished = tasks.filter(t => t.state === "committed").length;
  const current = [...tasks].sort((a, b) => (priority[a.state] ?? 2) - (priority[b.state] ?? 2) ||
    (b.completed_at || 0) - (a.completed_at || 0));
  const attention = current.find(t => ["blocked", "question", "interrupted"].includes(t.state));
  const active = (run.turns || []).filter(t => t.state === "running" && !["eval", "release"].includes(t.role));
  const chat = (run.conversation || []).filter(m => m.text).reverse();
  const candidates = (run.candidates || []).filter(c => (c.round || 1) === (run.round || 1));
  const agents = [];
  for (const [role, names] of [
    ["coordinator", [run.input.coordinator, ...active.filter(t => t.role !== "worker").map(t => t.agent)]],
    ["worker", [...run.input.workers, ...active.filter(t => t.role === "worker").map(t => t.agent)]],
  ]) {
    for (const name of new Set(names.filter(Boolean))) {
      const agent = `${role}:${name}`;
      const working = active.some(t => t.agent === name && (role === "worker") === (t.role === "worker"));
      agents.push({ id:agent, details:{agent}, text:name, state:working ? "running" : "idle" });
    }
  }
  // Stable sort preserves roster order within each group as turns start and finish.
  agents.sort((a, b) => Number(b.state === "running") - Number(a.state === "running"));
  return <section className="run-dashboard" aria-label="Run dashboard">
    {run.state === "review" && <div className="review-ready">
      <PackageCheck aria-hidden="true"/>
      <strong>{implementations.length
        ? (implementations.length === 1 ? "Checks passed. Review the changes." : implementations.length + " implementations ready for review")
        : "Results ready for review"}</strong>
      <Button asChild variant="default" className="primary">
        <RouteLink reset values={runDestination(run.id, implementations.length ? "implementations" : "experiment")}>
          {implementations.length ? "Review work" : "Review results"}<ArrowRight aria-hidden="true"/>
        </RouteLink>
      </Button>
    </div>}
    {attention && <div className="dashboard-attention">
      <div><span>Needs attention</span><strong>{shortSummary(attention.goal) || attention.id}</strong><Status state={attention.state}/></div>
      <RouteLink reset values={{...runDestination(run.id, "milestones"), milestone:attention.id}}>View milestone <ArrowUpRight aria-hidden="true"/></RouteLink>
    </div>}
    <DashboardCard run={run} title="Milestones" tab="milestones" icon={ListTree}>
      {tasks.length ? <>
        <div className="dashboard-progress"><strong>{finished} / {tasks.length}</strong> complete</div>
        <Progress aria-label="Milestones complete" value={100 * finished / tasks.length}/>
        <Entries run={run} tab="milestones" title="milestones" rows={current.map(t => ({
          id:t.id, details:{milestone:t.id}, text:shortSummary(t.goal) || t.id, state:t.state
        }))}/>
      </> : <div className="pending-plan">
        <p>{run.state === "planning" ? "The coordinator is splitting your brief into milestones." : "No milestones in this round."}</p>
        {run.input.prompt && <blockquote>{shortSummary(run.input.prompt, 180)}</blockquote>}
      </div>}
    </DashboardCard>
    <DashboardCard run={run} title="Metrics" tab="metrics" icon={ChartNoAxesCombined}>
      <DashboardMetrics run={run} api={api} working={active.length}/>
    </DashboardCard>
    <DashboardCard run={run} feed title="Activity Log" tab="activity" icon={Activity}>
      <RecentFeed run={run} tab="activity" title="activity" api={api} path={path + "/activity?size=20"} revision={run.revision} field="items" empty="No agent activity yet."
        toRow={row => ({id:row.id, details:{turn:row.id}, text:shortSummary(row.detail, 85) || activityRoles[row.role] || row.role, state:row.state})}/>
    </DashboardCard>
    <DashboardCard run={run} title="Agents" tab="agents" icon={Users}>
      <Entries run={run} tab="agents" title="agents" rows={agents}/>
    </DashboardCard>
    <DashboardCard run={run} title="Coordinator chat" tab="chat" icon={MessageSquare} onNavigate={onOpenChat}>
      <p>{coordinatorStatus(run)}</p>
      <Entries run={run} tab="chat" title="coordinator chat" onNavigate={onOpenChat} rows={chat.map(m => ({
        id:m.id, details:{reply:m.id}, by:m.role === "user" ? "You" : m.role === "reviewer" ? "Coordinator review" : "Coordinator", text:shortSummary(m.text, 100)
      }))}/>
    </DashboardCard>
    <DashboardCard run={run} feed title="Agent messages" tab="messages" icon={MessagesSquare}>
      <RecentFeed run={run} tab="messages" title="agent messages" api={api} path={path + "/messages"} revision={run.mail_revision} field="messages" empty="No messages between agents yet."
        toRow={m => ({id:m.id, details:{message:m.id}, by:m.sender?.worker || m.sender?.name, text:shortSummary(m.text, 100)})}/>
    </DashboardCard>
    <DashboardCard run={run} title="Experiment" tab="experiment" icon={FlaskConical}>
      <p>Round {run.round || 1} · {candidates.length} {candidates.length === 1 ? "candidate" : "candidates"}</p>
      {run.round_goal && <p>{shortSummary(run.round_goal)}</p>}
    </DashboardCard>
    {!!implementations.length && <DashboardCard run={run} title="Implementations" tab="implementations" icon={PackageCheck}>
      <Entries run={run} tab="implementations" title="implementations" rows={implementations.map(c => ({
        id:c.id, details:{candidate:c.id, detail:"files"}, text:implementationLabel(c), state:run.landed_implementation_ids?.includes(c.id) ? "landed" : c.state
      }))}/>
    </DashboardCard>}
  </section>;
}

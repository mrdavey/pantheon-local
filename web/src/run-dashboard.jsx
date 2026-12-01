import React, { useEffect, useState } from "react";
import { Activity, ArrowUpRight, ChartNoAxesCombined, FlaskConical, ListTree, MessageSquare, MessagesSquare, PackageCheck, Users } from "lucide-react";
import { Card } from "./components/ui/card";
import { Progress } from "./components/ui/progress";
import { activityRoles } from "./activity-log";
import { formatDuration } from "./duration";
import { implementationLabel } from "./implementation";
import { destination } from "./navigation";
import { shortSummary } from "./run-summary";
import { coordinatorStatus, Loading, Status } from "./status";
import "./run-dashboard.css";

function DashboardCard({ run, navigate, tab, title, icon: Icon, children }) {
  const href = "?" + new URLSearchParams({ ...destination(run.id), tab });
  return <Card asChild><a className="dashboard-card" href={href} aria-label={`Open ${title}`} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    navigate(tab);
  }}>
    <h2><Icon aria-hidden="true"/>{title}<ArrowUpRight aria-hidden="true"/></h2>
    {children}
  </a></Card>;
}

function RecentFeed({ api, path, revision, field, empty, render }) {
  const [page, setPage] = useState(null);
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    api(path, undefined, controller.signal).then(result => {
      if (!controller.signal.aborted) { setPage(result[field]); setError(""); }
    }).catch(problem => { if (!controller.signal.aborted) setError(problem.message); });
    return () => controller.abort();
  }, [api, path, revision, field]);
  if (error) return <p role="status">{error}</p>;
  if (!page) return <Loading>Loading recent entries…</Loading>;
  return page.length ? <ul>{page.slice(0, 3).map(render)}</ul> : <p>{empty}</p>;
}

function Elapsed({ run }) {
  const start = Date.parse(run.started);
  const terminal = ["landed", "stopped"].includes(run.state);
  const end = Date.parse(run.state === "landed" ? run.selection?.landed_at : run.stopped_at);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (terminal) return;
    const interval = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(interval);
  }, [terminal]);
  const elapsed = (terminal ? end : now) - start;
  return Number.isFinite(elapsed) ? formatDuration(elapsed) : "—";
}

const priority = { running: 0, blocked: 1, question: 1, interrupted: 1, pending: 2, committed: 3 };

export function RunDashboard({ run, api, implementations, navigate }) {
  const card = { run, navigate };
  const path = "/runs/" + run.id;
  const tasks = (run.tasks || []).slice(run.task_start || 0).filter(t => !["superseded", "abandoned"].includes(t.state));
  const finished = tasks.filter(t => t.state === "committed").length;
  const current = [...tasks].sort((a, b) => (priority[a.state] ?? 2) - (priority[b.state] ?? 2) ||
    (b.completed_at || 0) - (a.completed_at || 0)).slice(0, 3);
  const active = (run.turns || []).filter(t => t.state === "running" && !["eval", "release"].includes(t.role));
  const chat = (run.conversation || []).filter(m => m.text).slice(-2).reverse();
  const candidates = (run.candidates || []).filter(c => (c.round || 1) === (run.round || 1));
  return <section className="run-dashboard" aria-label="Run dashboard">
    <DashboardCard {...card} title="Milestones" tab="milestones" icon={ListTree}>
      {tasks.length ? <>
        <div className="dashboard-progress"><strong>{finished} / {tasks.length}</strong> complete</div>
        <Progress aria-label="Milestones complete" value={100 * finished / tasks.length}/>
        <ul>{current.map(task => <li key={task.id}><span>{shortSummary(task.goal) || task.id}</span><Status state={task.state}/></li>)}</ul>
      </> : <p>{run.question || "No milestones yet."}</p>}
    </DashboardCard>
    <DashboardCard {...card} title="Metrics" tab="metrics" icon={ChartNoAxesCombined}>
      <dl className="dashboard-metrics">
        <div><dt>Settled tokens</dt><dd>{run.tokens?.toLocaleString() ?? "—"}</dd></div>
        <div><dt>Elapsed</dt><dd><Elapsed run={run}/></dd></div>
        <div><dt>Agents working</dt><dd>{active.length}</dd></div>
      </dl>
    </DashboardCard>
    <DashboardCard {...card} title="Activity Log" tab="activity" icon={Activity}>
      <RecentFeed api={api} path={path + "/activity?size=3"} revision={run.revision} field="items" empty="No activity yet."
        render={row => <li key={row.id}><span>{shortSummary(row.detail, 85) || activityRoles[row.role] || row.role}</span><Status state={row.state}/></li>}/>
    </DashboardCard>
    <DashboardCard {...card} title="Agents" tab="agents" icon={Users}>
      <ul>{[...new Set([run.input.coordinator, ...active.map(t => t.agent), ...run.input.workers])].slice(0, 4).map(id =>
        <li key={id}><span>{id}</span><Status state={active.some(t => t.agent === id) ? "running" : "idle"}/></li>)}</ul>
    </DashboardCard>
    <DashboardCard {...card} title="Coordinator chat" tab="chat" icon={MessageSquare}>
      <p>{coordinatorStatus(run)}</p>
      {!!chat.length && <ul>{chat.map(m => <li key={m.id}><span><small>{m.role === "user" ? "You" : "Coordinator"}</small>{shortSummary(m.text, 100)}</span></li>)}</ul>}
    </DashboardCard>
    <DashboardCard {...card} title="Agent messages" tab="messages" icon={MessagesSquare}>
      <RecentFeed api={api} path={path + "/messages"} revision={run.mail_revision} field="messages" empty="No agent messages yet."
        render={m => <li key={m.id}><span><small>{m.sender?.worker || m.sender?.name}</small>{shortSummary(m.text, 100)}</span></li>}/>
    </DashboardCard>
    <DashboardCard {...card} title="Experiment" tab="experiment" icon={FlaskConical}>
      <p>Round {run.round || 1} · {candidates.length} {candidates.length === 1 ? "candidate" : "candidates"}</p>
      {run.round_goal && <p>{shortSummary(run.round_goal)}</p>}
    </DashboardCard>
    {!!implementations.length && <DashboardCard {...card} title="Implementations" tab="implementations" icon={PackageCheck}>
      <ul>{implementations.slice(0, 3).map(c => <li key={c.id}><span>{implementationLabel(c)}</span><Status state={run.landed_implementation_ids?.includes(c.id) ? "landed" : c.state}/></li>)}</ul>
    </DashboardCard>}
  </section>;
}

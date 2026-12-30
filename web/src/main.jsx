import { Card } from "./components/ui/card";
import { Alert } from "./components/ui/alert";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Textarea } from "./components/ui/textarea";
import { Label } from "./components/ui/label";
import {
  Status, Loading, LoadingProvider, conversationLoadingMessage, preparingMilestones,
  runLoadingMessage, runStatus, statusLabel, waitingForCoordinator,
} from "./status.jsx";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./components/ui/tooltip";
import { WorkbenchHeader, RunFooter } from "./workbench-shell";
import { LayoutDashboard, PackageCheck, ListTree, Activity, ChartNoAxesCombined, FlaskConical, MessageSquare, MessagesSquare, Users, Layers, Inbox as InboxIcon, Settings, FolderOpen, PanelLeftClose, PanelLeftOpen } from "lucide-react";
import { captureRoute, changeRoute, useRoute, destination, runDestination } from "./navigation";
import { RunFamily } from "./run-family";
import { RunDashboard } from "./run-dashboard";
import RunsIndex from "./runs-index";
import { ActivityLog } from "./activity-log";
import { Metrics } from "./metrics";
import { ImplementationFiles } from "./implementation-files";
import { DeliveryAction, implementationLabel } from "./implementation.jsx";
import { Dialog } from "./dialog.jsx";
import React, { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { RunSettings } from "./run-settings.jsx";
import { createRoot } from "react-dom/client";
import "./style.css";
import "./work.css";
import { DiffExplorer, TurnOutput } from "./evidence.jsx";
import { Markdown } from "./markdown.jsx";
import { runTitle, runProjectPath, runInitials, shortSummary, activeInboxItem, inboxItems, canPauseRelease } from "./run-summary.js";
import { AgentSetup } from "./setup.jsx";
import { Brief } from "./brief.jsx";
import { Experiment, Inbox, QuestionChoices, ReleaseList } from "./experiments.jsx";
import { Conversation, forgetConversation, messageLimitError } from "./conversation.jsx";
import { branchName } from "./review.jsx";

import "./workspace.css";
import "./workbench-shell.css";

const RunAgents = lazy(() => import("./run-agents"));
const Milestones = lazy(() => import("./milestones"));
const AgentMessages = lazy(() => import("./agent-messages"));

const tokenKey = "local-swarm-token";
const [launchToken, ...launchOptions] = location.hash.slice(1).split("&");
const token = launchToken || sessionStorage.getItem(tokenKey);
const cwdKey = "local-swarm-launch-folder";
if (launchToken) {
  const cwd = new URLSearchParams(launchOptions.join("&")).get("cwd");
  if (cwd) sessionStorage.setItem(cwdKey, cwd);
  else sessionStorage.removeItem(cwdKey);
}
if (location.hash && token) {
  sessionStorage.setItem(tokenKey, token);
  history.replaceState(null, "", location.pathname + location.search);
}

// A terminal link can open in a tab already showing the same loopback address.
window.addEventListener("hashchange", () => {
  if (/^#[a-f0-9]{64}(?:&|$)/.test(location.hash)) location.reload();
});

async function api(path, body, signal) {
  const response = await fetch("/api" + path, {
    method: body === undefined ? "GET" : "POST",
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  if (!response.ok) {
    const detail = await response.json().catch(() => null);
    const problem = new Error(response.status === 401 ? "Open the workbench link in Terminal or press Enter in the Pantheon launcher." : detail?.error || response.statusText || `Request failed (${response.status}).`);
    problem.status = response.status;
    throw problem;
  }
  return response.json();
}

function Question({ text, choices, onAnswer, busy, submitLabel = "Send answer", inbox = false }) {
  const [answer, setAnswer] = useState("");
  const [error, setError] = useState("");
  const errorId = React.useId();
  const problem = inbox && messageLimitError(answer);
  const ready = !busy && !problem && answer.trim();
  const edit = value => { setAnswer(value); setError(""); };
  return <form className="answer" onSubmit={(event) => {
    event.preventDefault();
    if (ready) { setError(""); onAnswer(answer, setError); }
  }}>
    <Markdown>{text}</Markdown>
    <QuestionChoices choices={choices} onChoose={edit} />
    <Textarea aria-label={text} required rows={2} value={answer} onChange={(event) => edit(event.target.value)}
      aria-invalid={!!problem} aria-describedby={problem || error ? errorId : undefined}/>
    <Button variant="default" className="primary" type="submit" disabled={!ready}>{submitLabel}</Button>
    {(problem || error) && <p id={errorId} className="notice error" role="alert">{problem || error}</p>}
  </form>;
}

function Evidence({ path, kind, name, refreshable }) {
  const [text, setText] = useState(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [reload, setReload] = useState(0);
  useEffect(() => {
    const request = new AbortController();
    setError("");
    setLoading(true);
    api(path, undefined, request.signal).then((value) => {
      if (!request.signal.aborted) setText(value);
    }).catch((problem) => {
      if (!request.signal.aborted) setError(problem.message);
    }).finally(() => {
      if (!request.signal.aborted) setLoading(false);
    });
    return () => request.abort();
  }, [path, reload]);
  return <>
    {error && <p className="notice error" role="alert">{error}</p>}
    {loading && <Loading>{kind === "diff" ? "Loading changes…" : "Loading output…"}</Loading>}
    {text !== null && (kind === "diff" ? <DiffExplorer text={text} /> : <TurnOutput name={name} source={text} />)}
    {(error || refreshable) && <Button variant="outline" disabled={loading} onClick={() => setReload(reload + 1)}>{error ? "Try again" : "Refresh log"}</Button>}
  </>;
}

function Candidate({ route, run, candidate, act, busy, name, landed, explain, openMilestone, verifyImplementation }) {
  const evalTurn = (run.turns || []).findLast((turn) => turn.role === "eval" && (turn.task === candidate.id || turn.id === candidate.evidence));
  const panel = route.tab === "implementations" && route.candidate === candidate.id ? route.detail : "";
  const show = detail => changeRoute({candidate:detail ? candidate.id : null, detail, file:null});
  const [target, setTarget] = useState("");
  const needsSelection = !!run.input.recipe.rubric && run.selection?.candidate !== candidate.id;
  const canLand = !candidate.baseline && candidate.eligible !== false && (candidate.policy || 0) === (run.policy || 0) &&
    (candidate.round || 0) === (run.round || 0) && candidate.state === "passed" && run.state === "review" && !run.suite_proposal;
  const tasks = (candidate.tasks || []).map(id => run.tasks?.find(t => t.id === id)).filter(Boolean);
  const terminalTasks = tasks.filter(t => !tasks.some(next => next.depends?.includes(t.id)));
  const finalTask = tasks.find(t => t.commit === candidate.commit) ||
    terminalTasks.sort((a,b) => (a.completed_at || 0) - (b.completed_at || 0)).at(-1);
  const blocked = (run.inbox || []).some((q) => q.state === "open" && q.blocking &&
    (!q.tasks?.length || q.tasks.some((task) => candidate.tasks?.includes(task))));
  const evidence = panel === "diff" && candidate.commit ? {kind:"diff", path:"/runs/" + run.id + "/diff/" + candidate.id} :
    panel === "checks" && evalTurn ? {kind:"checks", path:"/runs/" + run.id + "/turns/" + evalTurn.id} : null;
  return <Card asChild><article className="row work-result">
    <header>{name ? <h3>{name}</h3> : <h2>Implementation</h2>}<div className="implementation-badges">
      <Status state={candidate.state} />{landed && <Status state="landed" />}
    </div></header>
    {candidate.tasks?.length > 0 && <p>{candidate.tasks.length} {candidate.tasks.length === 1 ? "milestone" : "milestones"} included</p>}
    {candidate.detail && <p>{shortSummary(candidate.detail)}</p>}
    {canLand && <>
      {!run.repo.Target && <Label>Target branch<Input value={target} onChange={(event) => setTarget(event.target.value)} /></Label>}
      {needsSelection && <p>Select this implementation in Experiment after reviewing the criteria.</p>}
      {blocked && <p>Answer the open questions in Needs you before merging.</p>}
      <div className="actions">
        <DeliveryAction {...{run, candidate, act}} disabled={busy || blocked || needsSelection || !!run.combination || (!run.repo.Target && !target.trim())}
          command={{ kind: "land", candidate: candidate.id, text: target }}>
          {run.repo.Target ? `Land on ${branchName(run.repo.Target)}` : "Land locally"}
        </DeliveryAction>
        <Button variant="outline" disabled={busy || !!run.combination} onClick={() => show("revision")}>Request change</Button>
      </div>
      {panel === "revision" && <Dialog title="Request a change" onClose={() => show(null)}>
        <Question text="What should the team change before you merge?" submitLabel="Request revision" busy={busy} onAnswer={async (text, onError) => {
          const stillHere = captureRoute();
          if (await act({ kind: "change", candidate: candidate.id, text }, onError) && stillHere()) show(null);
        }} /></Dialog>}
    </>}
    {landed && <div className="actions">
      <Button variant="default" className="primary" onClick={() => changeRoute({page:"new", from:run.id, implementation:candidate.id}, {reset:true})}>Start new run</Button>
      <Button variant="outline" disabled={busy} onClick={() => verifyImplementation(run, candidate)}>Find and fix bugs</Button>
    </div>}
    <div className="actions result-tools">
      {candidate.commit && <Button variant="outline" disabled={busy} onClick={() => show("diff")}>View diff</Button>}
      {evalTurn && <Button variant="outline" disabled={busy} onClick={() => show("checks")}>View checks</Button>}
      {finalTask && <Button variant="outline" onClick={() => openMilestone(finalTask.id)}>View final milestone</Button>}
      <Button variant="outline" onClick={() => show("files")}>View details</Button>
    </div>
    {panel === "files" && <ImplementationFiles {...{api,run,candidate,explain}} path={route.file} onClose={() => show(null)} />}
    {evidence && <Dialog title={evidence.kind === "diff" ? "File changes" : "Acceptance checks"} className="evidence-dialog" onClose={() => show(null)}>
      <Evidence {...evidence} name="Acceptance checks" refreshable={evidence.kind === "checks" && evalTurn?.state === "running"} />
    </Dialog>}
  </article></Card>;
}

function successful(run) {
  const byId = new Map((run.candidates || []).map(candidate => [candidate.id, candidate]));
  const ordered = new Set([...(run.landed_implementation_ids || []), ...(run.implementation_ids || [])]);
  return Array.from(ordered, id => byId.get(id)).filter(Boolean);
}
const allViews = [
  ["dashboard", "Dashboard", LayoutDashboard], ["implementations", "Implementations", PackageCheck],
  ["milestones", "Milestones", ListTree], ["agents", "Agents", Users],
  ["chat", "Coordinator chat", MessageSquare], ["metrics", "Metrics", ChartNoAxesCombined],
  ["experiment", "Experiment", FlaskConical],
];
const basicViews = allViews.filter(([id]) => id !== "implementations");
const agentViews = [["agents", "Roster", Users], ["messages", "Agent messages", MessagesSquare], ["activity", "Activity Log", Activity]];
const visibleTabs = (implementations) => implementations.length ? allViews : basicViews;

// The recent runs and run views both scroll horizontally on small screens.
// Reveal the selection without scrolling the surrounding page.
function useNavigationStrip(selection, contents) {
  const ref = useRef(null);
  useLayoutEffect(() => {
    const strip = ref.current;
    if (!strip) return;
    const selected = strip.querySelector('[aria-pressed="true"],[aria-current="page"]');
    const edges = () => {
      strip.toggleAttribute("data-more-left", strip.scrollLeft > 1);
      strip.toggleAttribute("data-more-right", strip.scrollLeft + strip.clientWidth < strip.scrollWidth - 1);
    };
    const reveal = () => {
      if (selected) {
        const item = selected.getBoundingClientRect();
        const frame = strip.getBoundingClientRect();
        if (item.left < frame.left || item.right > frame.right) {
          strip.scrollLeft += item.left - frame.left - (frame.width - item.width) / 2;
        }
      }
      edges();
    };
    const resize = new ResizeObserver(reveal);
    resize.observe(strip);
    if (selected) resize.observe(selected);
    strip.addEventListener("scroll", edges);
    reveal();
    return () => {
      resize.disconnect();
      strip.removeEventListener("scroll", edges);
    };
  }, [selection, contents]);
  return ref;
}

function RunView({ runs, implementations, projectIssues, run, send, perform, busy, openRun, openInbox, settings, route, verifyImplementation, connected }) {
  const tabs = {dashboard:"dashboard",milestones:"work",agents:"agents",chat:"chat",messages:"messages",activity:"activity",metrics:"metrics",experiment:"experiment"};
  if (implementations.length) tabs.implementations = "implementations";
  useEffect(() => {
    if (!Object.hasOwn(tabs, route.tab)) changeRoute({tab:"dashboard", candidate:null, detail:null, file:null}, {replace:true});
  }, [run.id, route.tab, implementations.length]);
  const agentsView = ["agents", "messages", "activity"].includes(route.tab);
  const view = route.tab === "agents" && ["messages", "activity"].includes(route.section)
    ? route.section : Object.hasOwn(tabs, route.tab) ? tabs[route.tab] : "dashboard";
  const milestoneOrder = useRef({});
  useLayoutEffect(() => {
    if (view === "work") milestoneOrder.current = {taskSort:route.taskSort, taskOrder:route.taskOrder};
  }, [view, route.taskSort, route.taskOrder]);
  const setTab = (next, extra = {}, options) => {
    const tab = next === "work" ? "milestones" : next;
    changeRoute(runDestination(run.id, tab, tab === "milestones" ? {...milestoneOrder.current, ...extra} : extra), {reset:true, ...options});
  };
  // Defer the table and its legacy receipt requests until the first visit.
  // Keep it mounted thereafter so tab changes preserve sorting and drafts.
  const [workOpened, setWorkOpened] = useState(view === "work");
  useEffect(() => { if (view === "work") setWorkOpened(true); }, [view]);
  const [experimentOpened, setExperimentOpened] = useState(view === "experiment");
  const lastView = useRef(null);
  const selectedTask = view === "work" ? route.milestone : null;
  const setSelectedTask = (milestone, extra = {}) => changeRoute({tab:"milestones", milestone, turn:null, logPage:null, ...extra});
  const openMilestone = milestone => setTab("work", {milestone});
  const openActivity = () => setTab("activity");
  const openMessages = details => setTab("messages", details);
  const expandChat = () => { if (view !== "chat") lastView.current = route; setTab("chat"); };
  const openProposalReply = reply => {
    lastView.current = {...route, add:null, proposalRequest:null};
    setTab("chat", {reply}, {replace:true});
  };
  const [chatRequest, setChatRequest] = useState(null);
  const explain = (kind, id) => {
    setChatRequest({kind, id, key: crypto.randomUUID()});
  };
  const act = (body, onError) => send(run, body, onError);
  const landed = run.state === "landed" && run.detail;
  useEffect(() => { if (view === "experiment") setExperimentOpened(true); }, [view]);
  const nav = useNavigationStrip(view, implementations.length);

  const projectPath = runProjectPath(run);
  // Coordinator revisions replace the inbox item but can leave run.question unchanged.
  const planQuestion = run.state === "question" && run.inbox?.findLast(question =>
    question.source === "plan" && question.state === "open");
  const questionText = run.state === "question" && (planQuestion?.text || run.question);
  const questionVisible = questionText && ["work", "dashboard"].includes(view);
  const sameQuestion = questionVisible && projectIssues.length === 1 && projectIssues[0].run.id === run.id &&
    projectIssues[0].issue.id === planQuestion?.id;
  return <section className="panel run-workspace">
    <header className="run-heading">
      <div className="run-crumb"><a href="?page=runs" onClick={event => { if (!(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)) {event.preventDefault(); openRun("runs");} }}>Runs</a> <span>/</span> {run.id.slice(0,8)}</div>
      <div className="run-title"><h1 tabIndex={-1}>{runTitle(run)}</h1><Status state={run.state} run={run}/></div>
      <div className="run-meta">
        <Button variant="outline" className="text-button project-label" title={projectPath} aria-label="Open project folder" disabled={busy}
          onClick={() => perform(() => api("/runs/" + run.id + "/open-folder", {}), "Opening folder…")}><FolderOpen aria-hidden="true"/><span>{projectPath.split("/").filter(Boolean).at(-1) || projectPath}</span></Button>
        {settings}
      </div>
      <RunFamily run={run} runs={runs}/>
    </header>
    {projectIssues.length > 0 && !sameQuestion && <div className="notice project-inbox-banner" role="status">
      <div><strong>Needs you</strong><span>{projectIssues.length === 1 ? shortSummary(projectIssues[0].issue.text || projectIssues[0].issue.finding || projectIssues[0].issue.id) : `${projectIssues.length} items need your attention in this project.`}</span></div>
      <Button variant="outline" onClick={openInbox}>Review items</Button>
    </div>}
    <div className="run-body">
    <nav className="run-tabs" aria-label="Run views" ref={nav}>
      {visibleTabs(implementations).map(([tab, title, Icon]) =>
        <Button key={tab} variant="ghost" aria-label={tab === "chat" ? "Coordinator chat tab" : undefined}
          aria-pressed={tab === "agents" ? agentsView : view === tabs[tab]}
          onClick={tab === "chat" ? expandChat : () => setTab(tab)}>
          <Icon aria-hidden="true"/>{title}
        </Button>)}
    </nav>
    {agentsView && <nav className="agent-sections" aria-label="Agent views">
      {agentViews.map(([tab, title, Icon]) =>
        <Button key={tab} variant={view === tab ? "secondary" : "ghost"} aria-pressed={view === tab} onClick={() => setTab(tab)}><Icon/>{title}</Button>)}
    </nav>}
    <Conversation {...{ run, act, busy, api, chatRequest, openMilestone }} onOpenActivity={openActivity} expanded={view === "chat"} replyId={route.reply} onExpand={expandChat} onDock={() => lastView.current ? changeRoute(lastView.current, {reset:true}) : setTab("dashboard")} />
    <div className="run-decision" hidden={view !== "work" && view !== "dashboard"}>
    {view === "work" && run.detail && !landed && <div className="notice" role="status"><Markdown>{run.detail}</Markdown></div>}
    {questionText && <Question key={planQuestion ? `${planQuestion.id}:${planQuestion.revision}` : questionText}
      text={questionText} choices={planQuestion?.choices} inbox={!!planQuestion} busy={busy} onAnswer={text => act(planQuestion
        ? { kind: "answer-inbox", task: planQuestion.id, text }
        : { kind: "answer", text })} />}

    </div>
    {view === "implementations" && <section aria-label="Successful implementations">
      <h2 className="visually-hidden">Successful implementations</h2>
      {implementations.map(candidate => <Candidate key={candidate.id} name={implementationLabel(candidate)} landed={run.landed_implementation_ids?.includes(candidate.id)}
        {...{route,candidate,run,act,busy,explain,openMilestone,verifyImplementation}} />)}
    </section>}
    {view === "dashboard" && <RunDashboard key={run.id} {...{run, api, implementations}} onOpenChat={() => { lastView.current = route; }} />}
    {view === "metrics" && <Metrics key={run.id} run={run} api={api} />}
    {view === "agents" && <Suspense fallback={<Loading>Loading agents…</Loading>}><RunAgents key={run.id} {...{run, route, api, openMilestone, openMessages}} /></Suspense>}
    {view === "messages" && <Suspense fallback={<Loading>Loading messages…</Loading>}><AgentMessages {...{run, route, api, connected}} /></Suspense>}
    {view === "activity" && <ActivityLog route={route} {...{run,api,explain}} />}
    {["experiment","work"].includes(view) && <ReleaseList {...{ run, act, busy }} />}
    {(experimentOpened || view === "experiment") && <div hidden={view !== "experiment"}><Experiment active={view === "experiment"} {...{ run, act, perform, api, busy, openRun, explain }} /></div>}
    {(workOpened || view === "work") && <div hidden={view !== "work"} className="work-view">
      <Suspense fallback={view === "work" ? <Loading>Loading milestones…</Loading> : null}>
        <Milestones route={route} selected={selectedTask} setSelected={setSelectedTask} {...{run,api,act,busy,explain,openProposalReply,openMessages}} question={task => <Question key={task.question} text={task.question} busy={busy} onAnswer={text => act({kind:"answer",text,task:task.id})} />}/>
      </Suspense>
    </div>}
    </div>
  </section>;
}

const checkAgents = (signal) => api("/setup/status", undefined, signal);
const saveModel = (input) => api("/setup/model", input);

function decisionInputs(run, command) {
  if (["dismiss-issue", "restore-issue"].includes(command.kind)) {
    return JSON.stringify((command.text === "question" ? run.inbox : run.tasks)?.find(item => item.id === command.task));
  }
  if (command.kind === "answer-inbox") return JSON.stringify(run.inbox?.find((q) => q.id === command.task));
  if (command.kind === "resume") {
    const tasks = (run.tasks || []).slice(run.task_start || 0).filter(task =>
      command.task ? task.id === command.task : ["blocked", "interrupted"].includes(task.state));
    return JSON.stringify([run.state, run.stopped_from, run.generation, run.round, run.policy, run.observer_error,
      command.tokens == null ? null : run.input.token_target,
      tasks.map(task => [task.id, task.state, task.conflict, task.failure_observation])]);
  }
  if (["hold-release", "resume-release", "cancel-release"].includes(command.kind)) {
    const release = run.releases?.find(item => item.id === command.task);
    // A build may finish while the hold is in flight. Only a hold can follow
    // that progress, and only before promotion of the same commit and target.
    if (command.kind === "hold-release" && canPauseRelease(release) && !release.held) {
      return JSON.stringify([release.id, release.commit, release.destination]);
    }
    return JSON.stringify(release);
  }
  const candidates = (run.candidates || []).filter((c) =>
    c.id === command.candidate || command.donors?.includes(c.id));
  return JSON.stringify([run.state, run.generation, run.round, run.policy, run.repo.Target, run.landing,
    run.input.delivery, run.input.destination, run.held, run.combination, run.selection, candidates,
    (run.inbox || []).filter((q) => q.state === "open" && q.blocking),
    command.kind === "update-suite" ? run.suite_proposal : null]);
}

function App() {
  const [setup, setSetup] = useState(null);
  const [runs, setRuns] = useState([]);
  const route = useRoute();
  const selection = route.page === "run" ? route.run : route.page === "new" ? "" : route.page;
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("pantheon-sidebar") === "icons");
  const [agentChoice, setAgentChoice] = useState(null);
  const [availability, setAvailability] = useState(null);
  const report = availability && { ...availability, setup };
  const [checking, setChecking] = useState(true);
  const [checkError, setCheckError] = useState("");
  const agentRequest = useRef(null);
  const modelWrites = useRef(new Set());
  const [savingModels, setSavingModels] = useState([]);
  function updateSetup(change) {
    // Status checks read settings before probing the agents. Keep intervening saves.
    agentRequest.current?.changes.push(change);
    setSetup(change);
  }
  async function refreshAgents() {
    agentRequest.current?.controller.abort();
    const controller = new AbortController();
    const request = { controller, changes: [] };
    agentRequest.current = request;
    setChecking(true);
    setCheckError("");
    try {
      const { setup: config, ...next } = await checkAgents(controller.signal);
      if (!controller.signal.aborted) {
        setSetup(request.changes.reduce((current, change) => change(current), config));
        setAvailability(next);
      }
    } catch (problem) {
      if (!controller.signal.aborted) setCheckError(problem.message);
    } finally {
      if (agentRequest.current === request) {
        agentRequest.current = null;
        if (!controller.signal.aborted) setChecking(false);
      }
    }
  }
  const [startup, setStartup] = useState(0);
  const [connectionError, setConnectionError] = useState(null);
  const [error, setError] = useState("");
  const [pending, setPending] = useState("");
  const working = useRef(false);
  const cursor = useRef(0);
  const main = useRef(null);
  const recent = runs.slice(0, 8);
  const recentNav = useNavigationStrip(selection, recent.map(run => run.id).join(","));
  const focusPage = useRef(false);
  const settingsId = route.settings;
  const [dismissedUpdate, setDismissedUpdate] = useState(() => sessionStorage.getItem("local-swarm-dismissed-update") || "");
  const update = setup?.update && setup.update.latest !== dismissedUpdate ? setup.update : null;
  const deleted = useRef(new Set());
  const apply = (run) => {
    if (run.deleted) {
      deleted.current.add(run.id);
      forgetConversation(run.id);
      setRuns(items => items.filter(item => item.id !== run.id));
      const currentRoute = new URLSearchParams(location.search);
      if (currentRoute.get("run") === run.id) {
        focusPage.current = true;
        changeRoute({page:"runs"}, {reset:true, replace:true});
      }
      else if (currentRoute.get("settings") === run.id) changeRoute({settings:null, brief:null}, {replace:true});
      return;
    }
    if (deleted.current.has(run.id)) return;
    setRuns((current) => current.some((item) => item.id === run.id) ? current.map((item) => item.id === run.id && (item.revision || 0) <= (run.revision || 0) ? run : item) : [run, ...current]);
  };
  const navigate = (next, tab) => {
    if (next === selection && !tab && !(next === "" && route.from)) return;
    focusPage.current = true;
    setError("");
    const target = destination(next);
    changeRoute(target.page === "run" ? runDestination(next, tab || "dashboard") : target, {reset:true});
  };
  useEffect(() => {
    if (!focusPage.current) return;
    const title = [...main.current.querySelectorAll("h1")].find((heading) => !heading.closest("[hidden]"));
    if (selection === "runs" && !runs.length) return;
    focusPage.current = false;
    title?.focus();
  }, [selection, route.tab, route.section, route.from]);
  const perform = async (fn, message = "Saving…", onError) => {
    if (working.current) return false;
    working.current = true;
    const stillHere = captureRoute();
    setError("");
    setPending(message);
    try {
      await fn();
      return true;
    } catch (problem) {
      if (onError && stillHere()) onError(problem.message);
      else setError(problem.message);
      return false;
    } finally {
      working.current = false;
      setPending("");
    }
  };
  const send = (run, body, onError) => perform(async () => {
    const guarded = ["dismiss-issue", "restore-issue", "answer", "answer-inbox", "approve-host-verification", "select", "keep-baseline", "combine", "new-round", "land", "hold", "unhold", "resume",
      "hold-release", "resume-release", "cancel-release", "update-suite"].includes(body.kind);
    const path = "/runs/" + run.id;
    const id = body.id || crypto.randomUUID();
    const original = guarded ? decisionInputs(run, body) : "";
    let revision = run.revision;
    for (let attempt = 0; ; attempt++) {
      try {
        apply(await api(path, { ...body, id, ...(guarded ? { expected_revision: revision } : {}) }));
        return;
      } catch (problem) {
        // The daemon may have committed a message before the connection failed.
        // Read its receipt first so a large attachment needn't be sent again.
        if (["chat", "propose-milestones"].includes(body.kind) && (!problem.status || problem.status >= 500)) {
          const latest = await api(path).catch(() => null);
          if (latest?.conversation?.some(message => message.request_id === id)) {
            apply(latest);
            return;
          }
        }
        if (!guarded || problem.status !== 409 || attempt >= 2) throw problem;
        const latest = await api(path);
        apply(latest);
        // Legacy inline questions have no durable identity to compare after a conflict.
        if (body.kind === "answer" || original !== decisionInputs(latest, body)) throw problem;
        revision = latest.revision;
      }
    }
  }, ({
    land: "Landing candidate…",
    "propose-milestones": preparingMilestones,
    chat: waitingForCoordinator,
  })[body.kind] || "Saving…", onError);
  useEffect(() => {
    const controller = new AbortController();
    let timer;
    const sync = async () => {
      let delay = 750;
      try {
        const latest = await api("/events?after=" + cursor.current, undefined, controller.signal);
        if (controller.signal.aborted) return;
        for (const update of latest) { apply(update.run); cursor.current = update.number; }
        if (latest.length >= 100) delay = 0;
        setConnectionError(null);
      } catch (problem) {
        if (!controller.signal.aborted) setConnectionError(problem);
        if (problem.status === 401) return;
      }
      if (!controller.signal.aborted) timer = setTimeout(sync, delay);
    };
    Promise.all([api("/setup", undefined, controller.signal), api("/snapshot", undefined, controller.signal)]).then(([config, snapshot]) => {
      if (controller.signal.aborted) return;
      cursor.current = snapshot.cursor;
      setSetup(config);
      setRuns(snapshot.runs);
      if (!new URLSearchParams(location.search).has("page")) {
        changeRoute({page: snapshot.runs.length ? "runs" : config.coordinator ? "new" : "setup"}, {reset:true, replace:true});
      }
      refreshAgents();
      sync();
    }).catch((problem) => {
      if (!controller.signal.aborted) setConnectionError(problem);
    });
    return () => { controller.abort(); agentRequest.current?.controller.abort(); clearTimeout(timer); };
  }, [startup]);

  useEffect(() => {
    if (setup && !["run","setup","inbox","new","runs"].includes(route.page)) changeRoute({page:runs.length ? "runs" : "new"}, {reset:true, replace:true});
    if (setup && !runs.length && selection === "runs") changeRoute({page:"new"}, {reset:true, replace:true});
  }, [setup, runs.length, selection, route.page]);
  const inbox = runs.flatMap(inboxItems).filter(activeInboxItem);
  const outstanding = inbox.length;
  const current = runs.find((run) => run.id === selection);
  const implementations = current ? successful(current) : [];
  useEffect(() => {
    const name = current ? runTitle(current) : ({ new:"New run", setup:"Agent setup", inbox:"Needs you", runs:"Runs" })[route.page];
    document.title = name ? name + " · Pantheon Local" : "Pantheon Local";
  }, [current, route.page]);
  const openPage = (next, tab) => {
    if (next === selection && !tab && current) tab = "dashboard";
    if (next === selection && !(next === "" && route.from) && (!tab || (route.tab === tab && !route.section))) {
      main.current?.querySelector("h1:not([hidden] *)")?.focus();
      return;
    }
    navigate(next, tab);
  };
  const projectIssues = current ? inbox.filter(({run}) => (run.project || run.id) === (current.project || current.id)) : [];
  const loadingRun = connectionError?.status !== 401 &&
    ((current && runLoadingMessage(current)) || runs.map(conversationLoadingMessage).find(Boolean));
  const followup = route.page === "new" && route.from ? runs.find(run =>
    run.id === route.from && run.landed_implementation_ids?.includes(route.implementation)) : null;
  const verifyImplementation = (run, candidate) => perform(async () => {
    const stillHere = captureRoute();
    const next = await api("/runs/" + run.id + "/implementations/" + candidate.id + "/verify", {});
    apply(next);
    if (stillHere()) navigate(next.id);
  }, "Starting correctness checks…");
  const useAgent = (name) => {
    setAgentChoice({ name });
    navigate("");
  };
  const onCreate = (run, openRun) => {
    apply(run);
    const coordinator = run.input.coordinator_profile || run.input.coordinator;
    const workers = [...new Set(run.input.worker_pool?.map(slot => slot.profile) || run.input.workers)];
    updateSetup(config => ({ ...config, coordinator, workers }));
    setAgentChoice(current => current === agentChoice ? null : current);
    if (openRun) navigate(run.id);
  };
  const updateModel = async (input) => {
    const { profile, ...fields } = input;
    const active = modelWrites.current;
    if (active.has(profile)) throw new Error("Wait for this model’s settings to finish saving.");
    active.add(profile);
    setSavingModels([...active]);
    try {
      const config = await saveModel(input);
      const saved = config.profiles[profile];
      const settings = Object.fromEntries(Object.keys(fields).map(key => [key, saved[key]]));
      updateSetup(current => ({
        ...current,
        profiles: {
          ...current.profiles,
          [profile]: { ...(current.profiles[profile] || saved), ...settings, detected: saved.detected },
        },
      }));
      return config;
    } finally {
      active.delete(profile);
      setSavingModels([...active]);
    }
  };
  const busy = !!pending;
  const settingsRun = runs.find(run => run.id === settingsId);
  const settingsButton = (run) => <Button variant="outline" type="button" className="run-settings-button" aria-label="Run settings" title="Run settings" onClick={() => { setError(""); changeRoute({settings:run.id, brief:null}); }}><Settings aria-hidden="true"/></Button>;
  const navProps = (id) => ({ "aria-current": selection === id ? "page" : undefined, onClick: () => navigate(id) });
  return <div className="app" data-collapsed={collapsed} data-page={route.page}>
    {!setup && !connectionError && <Loading top>Connecting to Pantheon Local…</Loading>}
    {setup && connectionError && connectionError.status !== 401 && <Loading top>Reconnecting to Pantheon Local…</Loading>}
    {setup && checking && <Loading top>Checking local agents…</Loading>}
    {savingModels.length > 0 && <Loading top>Saving model settings…</Loading>}
    {loadingRun && <Loading top>{loadingRun}</Loading>}
    {pending && <Loading top>{pending}</Loading>}
    <a className="skip-link" href="#main-content" onClick={(event) => { event.preventDefault(); main.current.focus(); }}>Skip to content</a>
    <WorkbenchHeader connected={!!setup && !connectionError} ready={!!setup}
      showNew={!["new", "runs"].includes(route.page)} {...{runs, current, openPage}}
      views={[...visibleTabs(implementations), ...agentViews.slice(1)]}/>
    <div className="workbench-content">
    <aside className="sidebar">
      {setup && <>
        <Button className="rail-toggle" variant="ghost" size="icon" aria-expanded={!collapsed} aria-controls="workspace-navigation" aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"} title={collapsed ? "Expand sidebar" : "Collapse sidebar"} onClick={() => {
          localStorage.setItem("pantheon-sidebar", collapsed ? "expanded" : "icons"); setCollapsed(!collapsed);
        }}>{collapsed ? <PanelLeftOpen/> : <PanelLeftClose/>}</Button>
        <div className="sidebar-content">
          <nav id="workspace-navigation" className="workspace-nav" aria-label="Workspace">
            <Button variant="ghost" aria-label="Runs" title="Runs" aria-current={["runs","new","run"].includes(route.page) ? "page" : undefined} onClick={()=>navigate(runs.length ? "runs" : "")}><Layers aria-hidden="true"/><span>Runs</span></Button>
            <Button variant="outline" aria-label="Agent setup" title="Agent setup" {...navProps("setup")}><Users aria-hidden="true"/><span>Agent setup</span></Button>
            <Button variant="outline" title="Needs you" {...navProps("inbox")}><InboxIcon aria-hidden="true"/><span>Needs you</span>{outstanding > 0 && <span className="nav-count"><span className="visually-hidden"> · </span>{outstanding}</span>}</Button>
          </nav>
          {runs.length > 0 && <div className="run-history">
            <div className="nav-heading">Recent runs</div>
            <nav ref={recentNav} className="run-nav" aria-label="Runs"><TooltipProvider delayDuration={200}>{recent.map((run) => {
              const title = runTitle(run, { truncate: !collapsed });
              const shortcut = <Button variant="outline" title={collapsed ? undefined : title + " · " + statusLabel(runStatus(run))} {...navProps(run.id)}>
                <span className="recent-initials" aria-hidden="true">{runInitials(title)}</span>
                <span className="run-name">{title}</span>
                <Status run={run} compact={collapsed} />
              </Button>;
              return <div className="run-nav-row" key={run.id}>
                {collapsed ? <Tooltip>
                  <TooltipTrigger asChild>{shortcut}</TooltipTrigger>
                  <TooltipContent side="right" className="recent-run-tooltip">
                    <strong>{title}</strong><span>{statusLabel(runStatus(run))}</span>
                  </TooltipContent>
                </Tooltip> : shortcut}
              </div>;
            })}</TooltipProvider></nav>
          </div>}
        </div>
      </>}
    </aside>
    <main ref={main} tabIndex={-1} id="main-content">
      {update && <div className="notice update-notice" role="status">
        <span>Update available: <strong>Pantheon Local v{update.latest}</strong> (you have v{update.current}). <a href={update.url} target="_blank" rel="noreferrer">View GitHub release ↗</a></span>
        <Button variant="outline" type="button" onClick={() => { sessionStorage.setItem("local-swarm-dismissed-update", update.latest); setDismissedUpdate(update.latest); }} aria-label="Dismiss update notice">×</Button>
      </div>}
      {connectionError && <Alert className="notice error" variant="destructive">
        <span>{connectionError.status === 401 ? connectionError.message : setup ? "Reconnecting to resume live updates…" : `Couldn’t load Pantheon Local. ${connectionError.message}`}</span>
        {!setup && connectionError.status !== 401 && <Button variant="outline" onClick={() => { setConnectionError(null); setStartup((value) => value + 1); }}>Try again</Button>}
      </Alert>}
      {error && <div className="feedback">
        <Alert className="notice error" variant="destructive"><span>{error}</span><Button variant="outline" onClick={() => setError("")} aria-label="Dismiss error">×</Button></Alert>
      </div>}
      {setup && selection === "" && route.from && !followup && <section><h1>This implementation is no longer available</h1>
        <Button onClick={() => navigate("runs")}>Back to runs</Button></section>}
      {setup && <div hidden={selection !== "" || !!route.from && !followup}>
        <Brief followup={followup} implementation={route.implementation} setup={setup} {...{ api, report, checking, checkError }} cwd={sessionStorage.getItem(cwdKey) || setup.cwd || ""} agentChoice={agentChoice} onSetup={() => navigate("setup")} {...{ onCreate, perform, busy }} />
      </div>}
      {selection === "runs" && setup && <RunsIndex {...{runs,navigate,route}}/>}
      {setup && route.page === "run" && !current && <section><h1>This run is no longer available</h1><Button onClick={()=>navigate(runs.length ? "runs" : "")}>Back to runs</Button></section>}
      {current ? <RunView runs={runs} implementations={implementations} route={route} key={current.id} run={current} verifyImplementation={verifyImplementation} connected={!connectionError} settings={settingsButton(current)} openRun={navigate} projectIssues={projectIssues} openInbox={() => changeRoute({page:"inbox", project:current.project || current.id}, {reset:true})} {...{ send, perform, busy }} /> :
        selection === "inbox" ? <Inbox runs={runs} act={send} open={navigate} busy={busy} /> :
        selection === "setup" ? <AgentSetup api={api} {...{ report, checking, savingModels }} error={checkError} refresh={refreshAgents} saveModel={updateModel} onContinue={useAgent} /> :
        null}
    </main>
    {current && <RunFooter run={current}/>}
    </div>
    {settingsRun && <RunSettings key={settingsRun.id} run={settingsRun} {...{ send, busy, error, api }} briefOpen={route.brief === "open"} setBriefOpen={open => changeRoute({brief:open ? "open" : null})}
      openWorking={() => perform(() => api("/runs/" + settingsRun.id + "/open-folder", {working:true}), "Opening working folder…")}
      onClose={() => { changeRoute({settings:null, brief:null}); setError(""); }}
      remove={() => perform(async () => {
        const result = await api("/runs/" + settingsRun.id + "/delete", {expected_revision: settingsRun.revision});
        apply(result);
      }, "Deleting run…")} />}
  </div>;
}

createRoot(document.getElementById("root")).render(<LoadingProvider><App /></LoadingProvider>);

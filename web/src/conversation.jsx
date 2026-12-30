import { profileLabel, runModel } from "./setup";
import { ArrowUp, ChevronRight, Maximize2, MessageSquare, Minus } from "lucide-react";
import { Disclosure } from "./disclosure";
import { Button } from "./components/ui/button";
import { MilestoneLinks } from "./milestone-links";
import { Textarea } from "./components/ui/textarea";
import { AttachmentButton, FileList, addAttachments, encodeAttachments } from "./brief-files";
import React, { useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { Command } from "./evidence.jsx";
import { Markdown } from "./markdown.jsx";
import { overTokenTarget, shortSummary, suiteInUse } from "./run-summary.js";
import "./conversation.css";
import { Loading, coordinatorStatus, pendingConversation, waitingForCoordinator } from "./status.jsx";

// Keep unsent drafts and reading positions scoped to the run and this open page.
const drafts = new Map();
const readingPositions = new Map();
const emptyDraft = { text: "", files: [] };
const listeners = new Set();

// The daemon limits the trimmed UTF-8 payload, not JavaScript code units.
export function messageLimitError(text) {
  return new TextEncoder().encode(text.trim()).length > 6000
    ? "Shorten your message to 6,000 bytes or fewer." : "";
}

export function conversationUnavailable(run) {
  if (run.conversation?.length >= 200) return "This conversation has reached its 200-message limit.";
  if (run.state === "stopped") return "Resume the run to send a message.";
  if (overTokenTarget(run)) return "The run reached its token target. Open Run settings to continue.";
  return "";
}

// A response can arrive after leaving and reopening the same run.
function subscribeDraft(notify) {
  listeners.add(notify);
  return () => listeners.delete(notify);
}
function saveDraft(runId, text, files, fileError = "") {
  if (text || files.length || fileError) {
    // A rejected file or dismissed warning doesn't change the request payload.
    const previous = drafts.get(runId);
    const id = previous?.text === text && previous.files === files ? previous.id : crypto.randomUUID();
    drafts.set(runId, { id, text, files, fileError });
  } else drafts.delete(runId);
  for (const notify of listeners) notify();
}
export function forgetConversation(runId) {
  drafts.delete(runId);
  readingPositions.delete(runId);
}

// A lost response can leave a message in the queue and its draft on screen.
// Keep the same request ID for that draft until it succeeds or the inputs change.
export function useMessageSender(act, kind, draftId) {
  const pending = useRef(null);
  return async (text, files, onError) => {
    // The Add task dialog keeps its text locally. Chat owns a run-scoped draft.
    const id = draftId ?? (pending.current?.text === text ? pending.current.id : crypto.randomUUID());
    pending.current = { id, text };
    const attachments = files?.length ? await encodeAttachments(files) : undefined;
    if (!await act({ kind, id, text, attachments }, onError)) return null;
    pending.current = null;
    return id;
  };
}

function Proposal({ message, run, act, busy, openMilestone }) {
  const [failed, setFailed] = useState(false);
  const proposalId = useId();
  const canAdd = ["working", "review", "landed", "blocked", "checks"].includes(run.state) &&
    (run.state !== "blocked" || run.recipe_approved) && !run.landing && !run.combination && !suiteInUse(run);
  async function decide(kind) {
    setFailed(false);
    if (!await act({ kind, task: message.id })) setFailed(true);
  }

  return <section className="chat-proposal">
    <h3>Proposed milestones</h3>
    <ul>{message.tasks.map((task) => <li key={task.id} id={proposalId+task.id} tabIndex={-1}>
      <Markdown>{task.goal}</Markdown>
      <small>{task.worker}</small>{" "}
      <MilestoneLinks ids={task.depends} tasks={[...(run.tasks||[]),...message.tasks]} open={id=>{
        if (run.tasks?.some(t=>t.id===id)) openMilestone(id);
        else document.getElementById(proposalId+id)?.focus();
      }}/>
    </li>)}</ul>
    {message.checks?.length > 0 && <>
      <h4>Proposed checks</h4>
      <ul className="chat-checks">{message.checks.map((argv, index) => <li key={index}><Command argv={argv} /></li>)}</ul>
    </>}
    {message.proposal_state === "pending" ? <>
      <div className="chat-proposal-actions">
        <Button variant="outline" type="button" className="primary" disabled={busy || !canAdd} onClick={() => decide("accept-proposal")}>Add to run</Button>
        <Button variant="outline" type="button" disabled={busy} onClick={() => decide("dismiss-proposal")}>Dismiss proposal</Button>
      </div>
      {run.state === "landed" && <p>Adding these milestones starts a new round.</p>}
      {!canAdd && <p>Finish the current run step before adding these milestones.</p>}
      {failed && <p role="alert">Couldn’t update the proposal. Try again.</p>}
    </> : <p className="proposal-outcome">{message.proposal_state === "added" ? "Milestones added" : "Proposal dismissed"}</p>}
  </section>;
}

function referenceLabel(run, reference) {
  if (reference.kind === "activity") {
    const report = run.failure_log?.find(entry => entry.id === reference.id);
    if (report) return shortSummary(report.detail,60);
    const turn = run.turns?.find(t => t.id === reference.id);
    const item = turn?.role === "chat" ? run.conversation?.find(m => m.id === turn.task)?.text : run.tasks?.find(t => t.id === turn?.task)?.goal;
    return shortSummary(item || turn?.role || reference.id, 60);
  }
  const item = (reference.kind === "milestone" ? run.tasks : run.candidates)?.find((row) => row.id === reference.id);
  return shortSummary(item?.goal || item?.name || reference.id, 60);
}

function useLiveReply(api, runId, turnId, open) {
  const [preview, setPreview] = useState(null);
  useEffect(() => {
    if (!open || !turnId) return;
    const controller = new AbortController();
    let timer;
    async function read() {
      try {
        const text = await api(`/runs/${runId}/turns/${turnId}/reply`, undefined, controller.signal);
        if (!controller.signal.aborted) setPreview((current) => current?.turnId === turnId && current.text === text ? current : { turnId, text });
      } catch {
        // A later poll can recover; the run update carries the final answer or error.
      }
      if (!controller.signal.aborted) timer = setTimeout(read, 300);
    }
    read();
    return () => { controller.abort(); clearTimeout(timer); };
  }, [api, runId, turnId, open]);
  return turnId && preview?.turnId === turnId ? preview.text : "";
}

export function Conversation({ run, act, busy, api, chatRequest, expanded, replyId, onExpand, onDock, openMilestone, onOpenActivity }) {
  const coordinator = run.input.coordinator;
  const profile = run.profiles?.[coordinator];
  const { model, effort } = runModel(profile);
  const agent = profileLabel(coordinator, profile);
  const coordinatorDetails = <span className="composer-profile"><strong>{agent}</strong> · {model} · {effort}</span>;
  const panelId = useId();
  const [dockOpen, setOpen] = useState(false);
  const open = expanded || dockOpen;
  const draft = useSyncExternalStore(subscribeDraft, () => drafts.get(run.id) || emptyDraft);
  const { text, files, fileError } = draft;
  const activated = useRef(false);
  const [sendError, setSendError] = useState(false);
  const [sending, setSending] = useState(false);
  const sendMessage = useMessageSender(act, "chat", draft.id);
  const [attachment, setAttachment] = useState(null);
  const explained = useRef(null);
  const [atLatest, setAtLatest] = useState(() => !readingPositions.has(run.id));
  const launcher = useRef(null);
  const restoreFocus = useRef(false);
  const composer = useRef(null);
  const history = useRef(null);
  const reply = useRef(null);
  const messages = run.conversation || [];
  const focusedReply = expanded && messages.some(message => message.id === replyId) ? replyId : null;
  const lastReply = messages.filter(({ role }) => role === "coordinator").at(-1)?.id;
  const [seenReply, setSeenReply] = useState(lastReply);
  const unread = lastReply && lastReply !== seenReply;
  const pending = pendingConversation(run);
  const waiting = !!pending;
  const activeTurn = pending && run.turns?.findLast((turn) => turn.role === "chat" && turn.task === pending.id && turn.state === "running");
  const liveReply = useLiveReply(api, run.id, activeTurn?.id, open);
  const unavailable = conversationUnavailable(run);
  const limitError = messageLimitError(text);
  const limitId = useId();
  const available = !unavailable && !busy && !sending;
  const canSend = available && !limitError && !fileError && (!!text.trim() || files.length > 0) && !attachment;

  useEffect(() => {
    if (!chatRequest) return;
    readingPositions.delete(run.id);
    setAtLatest(true);
    setOpen(true);
    setAttachment(chatRequest);
    setSendError(false);
  }, [run.id, chatRequest]);

  async function askAbout(reference) {
    explained.current = reference.key;
    setSending(true);
    setSendError(false);
    const key = ({milestone:"task",implementation:"candidate",activity:"turn"})[reference.kind];
    const ok = await act({ kind: "chat", id:reference.key, text: `Explain this ${reference.kind}.`, [key]: reference.id });
    setSending(false);
    if (ok) setAttachment((current) => current?.key === reference.key ? null : current);
    else setSendError(true);
  }

  useEffect(() => {
    if (attachment && available && explained.current !== attachment.key) askAbout(attachment);
  }, [attachment, available]);

  useEffect(() => {
    if (open && atLatest) setSeenReply(lastReply);
  }, [open, atLatest, lastReply]);

  // Restore the reader's position on open. Follow replies only while at the bottom.
  useLayoutEffect(() => {
    if (!open) return;
    const log = history.current;
    log.scrollTop = readingPositions.get(run.id) ?? log.scrollHeight;
  }, [open, expanded, run.id, messages.length, waiting, liveReply, chatRequest]);

  useLayoutEffect(() => {
    if (!open) return;
    const log = history.current;
    const resize = new ResizeObserver(() => {
      if (!readingPositions.has(run.id)) log.scrollTop = log.scrollHeight;
    });
    resize.observe(log);
    return () => resize.disconnect();
  }, [open, expanded, run.id]);

  // When the keyboard or a short viewport pushes chat below the run header,
  // reveal the composer without moving the reader inside the message history.
  useLayoutEffect(() => {
    if (!expanded) return;
    const reveal = () => {
      const target = focusedReply ? history.current : composer.current?.form;
      target?.scrollIntoView({block:"nearest"});
    };
    reveal();
    window.addEventListener("resize", reveal);
    return () => window.removeEventListener("resize", reveal);
  }, [expanded, focusedReply]);

  useLayoutEffect(() => {
    if (!focusedReply || !reply.current) return;
    const log = history.current;
    log.scrollTop += reply.current.getBoundingClientRect().top - log.getBoundingClientRect().top;
    reply.current.focus({ preventScroll:true });
    trackPosition();
  }, [focusedReply]);

  function trackPosition() {
    const log = history.current;
    const nearEnd = log.scrollHeight - log.clientHeight - log.scrollTop < 24;
    if (nearEnd) readingPositions.delete(run.id);
    else readingPositions.set(run.id, log.scrollTop);
    setAtLatest(nearEnd);
  }

  useLayoutEffect(() => {
    if (open && activated.current) {
      activated.current = false;
      const target = window.matchMedia("(pointer: coarse)").matches ? history : composer;
      target.current.focus({ preventScroll: true });
    } else if (restoreFocus.current) {
      launcher.current.focus({ preventScroll: true });
      restoreFocus.current = false;
    }
  }, [open, expanded]);

  function close() {
    if (expanded) {
      activated.current = true;
      setOpen(true);
      onDock();
      return;
    }
    restoreFocus.current = true;
    setOpen(false);
  }

  function edit(value, nextFiles = files, error = fileError) {
    saveDraft(run.id, value, nextFiles, error);
    setSendError(false);
  }

  async function send(event) {
    event.preventDefault();
    if (!canSend) return;
    setSending(true);
    setSendError(false);
    let ok;
    try {
      ok = await sendMessage(text.trim() || "Review the attached files.", files);
    } catch (error) {
      const current = drafts.get(run.id);
      if (current?.files === files) saveDraft(run.id, current.text, files, error.message);
      setSending(false);
      return;
    }
    setSending(false);
    if (!ok) {
      setSendError(true);
      return;
    }
    // Never clear a later edit. If it still includes the files we just sent,
    // remove only those files, leaving newly selected files intact.
    const current = drafts.get(run.id);
    if (current === draft) saveDraft(run.id, "", []);
    else if (files.length && current) {
      const remaining = current.files.filter(file => !files.includes(file));
      if (remaining.length !== current.files.length) saveDraft(run.id, current.text, remaining, current.fileError);
    }
    composer.current?.focus({ preventScroll: true });
  }

  return <div className={expanded ? "conversation-page" : "coordinator-chat"}>
    {sending && <Loading top>Sending message…</Loading>}
    <div id={panelId} hidden={!open}>{open && <section role={expanded ? "region" : "dialog"} aria-label="Coordinator chat" className="chat-panel"
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.nativeEvent.isComposing && !event.defaultPrevented) {
          event.stopPropagation();
          close();
        }
      }}>
      {!expanded && <header className="chat-header">
        <h2>Coordinator chat</h2>
        <div className="chat-window-actions">
          <Button variant="ghost" size="icon" type="button" title="Full screen" aria-label="Full screen coordinator chat" onClick={() => { activated.current = true; onExpand(); }}><Maximize2 /></Button>
          <Button variant="ghost" size="icon" type="button" title="Minimize chat" aria-label="Minimize chat" onClick={close}><Minus /></Button>
        </div>
      </header>}
      <Button variant="ghost" className="coordinator-status" aria-label={"View activity log: " + coordinatorStatus(run)} onClick={() => {setOpen(false); onOpenActivity();}}>{coordinatorStatus(run)} <ChevronRight aria-hidden="true"/></Button>
      <div ref={history} className="chat-history" role="log" aria-label="Coordinator conversation" tabIndex={0}
        onScroll={trackPosition}>
        {messages.length === 0 && <p className="chat-empty">Ask about a decision or blocker, or request new work.</p>}
        {messages.map((message) => <article className={`chat-message${message.role === "user" ? " from-user" : ""}`} key={message.id}
          ref={message.id === focusedReply ? reply : undefined} tabIndex={message.id === focusedReply ? -1 : undefined}>
          <strong className="chat-author">{message.role === "user" ? "You" : message.role === "reviewer" ? "Coordinator review" : "Coordinator"}</strong>
          {message.context && <small className="chat-context">{referenceLabel(run, message.context)}</small>}
          <Markdown>{message.text}</Markdown>
          {!!message.attachments?.length && <ul aria-label="Attached files">{message.attachments.map(f=><li key={f.path}>{f.name}</li>)}</ul>}
          {message.state === "queued" && <small>Queued</small>}
          {message.state === "steered" && <small>Delivered to active turn</small>}
          {message.error && <p className="chat-error" role="alert">{message.error}</p>}
          {message.tasks?.length > 0 && <Proposal {...{ message, run, act, busy, openMilestone }} />}
        </article>)}
        {waiting && <article className="chat-message chat-live" aria-live="off">
          <strong className="chat-author">Coordinator</strong>
          {liveReply && <Markdown>{liveReply}</Markdown>}
          <span className="chat-progress" role="status"><i aria-hidden="true" />{liveReply ? "Writing…" : waitingForCoordinator}</span>
        </article>}
      </div>
      {!atLatest && <Button variant="outline" className="chat-latest" type="button" onClick={() => {
        history.current.scrollTop = history.current.scrollHeight;
        trackPosition();
      }}>Latest messages ↓</Button>}
      <form className="chat-composer" onSubmit={send}>
        {attachment && <div className="chat-attachment">
          <span>Explain {attachment.kind} · {referenceLabel(run, attachment)}</span>
          {sendError && <Button variant="outline" type="button" disabled={!available} onClick={() => askAbout(attachment)}>Retry</Button>}
          {!sending && <Button variant="outline" type="button" aria-label="Cancel explanation" onClick={() => { setAttachment(null); setSendError(false); }}>×</Button>}
        </div>}
        <FileList names={files.map(f=>f.name)} disabled={sending}
          remove={index => edit(text, files.filter((_,i) => i !== index), "")}/>
        {fileError && <div role="alert" className="chat-error"><span>{fileError}</span>
          <Button variant="ghost" type="button" onClick={() => edit(text, files, "")}>Dismiss</Button></div>}
        {sending && <p role="status">Sending…</p>}
        {unavailable && <p>{unavailable}</p>}
        {limitError && <p id={limitId} className="chat-error" role="alert">{limitError}</p>}
        {sendError && <p className="chat-error" role="alert">Couldn’t send. Try again.</p>}
        <div>
          <Textarea ref={composer} aria-label="Message" placeholder="Message the coordinator…" rows={2}
            aria-invalid={!!limitError} aria-describedby={limitError ? limitId : undefined}
            value={text} onChange={(event) => edit(event.target.value)} onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229) {
                event.preventDefault();
                event.currentTarget.form.requestSubmit();
              }
            }} />
          <div className="composer-actions">
            {expanded && <><AttachmentButton menu busy={sending || !!unavailable} label="Chat attachments" add={picked => {
              if (!picked.length) return;
              try { edit(text, addAttachments(files, picked), ""); }
              catch (error) { edit(text, files, error.message); }
            }}/>
              {coordinatorDetails}
            </>}
            <Button variant="default" type="submit" className="primary send-message" aria-label="Send" title="Enter to send · Shift+Enter for a new line" disabled={!canSend}>{expanded ? <ArrowUp/> : "Send"}</Button>
          </div>
        </div>
        {!expanded && <div className="dock-profile">{coordinatorDetails}</div>}
      </form>
    </section>}</div>
    {!expanded && <Button variant="outline" ref={launcher} type="button" className="chat-launcher" aria-label="Coordinator chat" title="Coordinator chat"
      aria-description={unread ? "New reply" : undefined} aria-expanded={open} aria-controls={panelId}
      aria-haspopup="dialog" onClick={() => {
        if (open) close();
        else { activated.current = true; setOpen(true); }
      }}>
      <MessageSquare aria-hidden="true" /><span>Coordinator chat</span>{unread && <span className="chat-unread" aria-hidden="true" />}
    </Button>}
  </div>;
}

export function RoutingEvidence({ route }) {
  if (!route) return null;
  const evidence = route.evidence;
  return <Disclosure className="routing-evidence" title={evidence ? "Why this model?" : "Why this worker?"}>
    <p>{route.reason} {evidence && <>Compared {route.compared} profiles.</>}</p>
    {evidence && <p>{evidence.model} · {evidence.agent}{evidence.effort && " · " + evidence.effort} · {evidence.score.toFixed(1)}%{evidence.cost_per_trial != null && " · $" + evidence.cost_per_trial.toFixed(2) + " per benchmark trial"}. <a href={evidence.source} target="_blank" rel="noreferrer">{evidence.suite}, {evidence.date}</a></p>}
  </Disclosure>;
}

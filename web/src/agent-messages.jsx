import React, { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { ArrowDown, ArrowLeft, ArrowRight, ChevronUp, Network, List } from "lucide-react";
import { Button } from "./components/ui/button";
import { NativeSelect, NativeSelectOption } from "./components/ui/native-select";
import { Disclosure } from "./disclosure";
import { Markdown } from "./markdown";
import { changeRoute, destination } from "./navigation";
import { shortSummary } from "./run-summary";
import { Loading } from "./status";
import "./agent-messages.css";

const receiptLabels = {
  queued: "Queued for next turn",
  included: "Included in prompt",
  presented: "Presented",
  acknowledged: "Acknowledged",
  uncertain: "Delivery uncertain",
  closed: "Delivery closed",
};
const formatTime = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const formatDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const pageSize = 25;

function timestamp(value) {
  if (value == null) return null;
  const date = new Date(value);
  return Number.isFinite(date.getTime()) ? date : null;
}

function Time({ at }) {
  const date = timestamp(at);
  return date && <time dateTime={date.toISOString()} title={date.toLocaleString()}>{formatTime.format(date)}</time>;
}

function identityName(identity) {
  if (!identity) return "Unknown agent";
  return identity.name || identity.id;
}

function params(path, entries) {
  const query = new URLSearchParams(entries);
  return query.size ? path + (path.includes("?") ? "&" : "?") + query : path;
}

function routeHref(values) {
  return "?" + new URLSearchParams(Object.entries(values).filter(([, value]) => value != null && value !== ""));
}

function RouteLink({ values, reset = false, replace = false, onNavigate, children, ...props }) {
  const state = reset ? {} : Object.fromEntries(new URLSearchParams(location.search));
  return <a {...props} href={routeHref({ ...state, ...values })} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    event.preventDefault();
    onNavigate?.(event.currentTarget);
    changeRoute(values, { reset, replace });
  }}>{children}</a>;
}

function RecipientDetails({ id, recipients, run, open, onOpenChange }) {
  return <Disclosure title="Delivery details" className="mail-delivery" id={id} open={open} onOpenChange={onOpenChange}>
    <ul>
      {recipients.map(({ identity, relay, state, at, turn, reason }) => (
        <li key={identity.id}>
          <span><strong>{identityName(identity)}</strong>
            {relay && <small>Via {identityName(relay)}</small>}
            {turn && <small><RouteLink values={{...destination(run.id), tab:"activity", turn}} reset
              aria-label={`View turn for ${identityName(relay || identity)}`}>View turn</RouteLink></small>}
          </span>
          <span className="mail-receipt" data-state={state}>{receiptLabels[state] || "Delivery unavailable"}{at != null && <> <Time at={at} /></>}</span>
          {reason && <small className="mail-delivery-reason">{reason}</small>}
        </li>
      ))}
    </ul>
  </Disclosure>;
}

function Message({ item, run, focused, inThread = false, replaceThread = false, onOpen, detailRef }) {
  const [showRecipients, setShowRecipients] = useState(false);
  const deliveryId = useId();
  const recipients = item.recipients || [];
  const visibleRecipients = recipients.slice(0, 2);
  const extra = recipients.length - visibleRecipients.length;
  const author = identityName(item.sender);
  const task = run.tasks?.find(value => value.id === item.sender?.milestone);
  const worker = item.sender?.worker || (!item.sender?.parent && task?.worker);
  const parentId = item.sender?.parent?.replace(/^milestone:/, "");
  const parent = run.tasks?.find(value => value.id === parentId);
  const assignment = [
    task?.goal && !task.goal.startsWith(author) && shortSummary(task.goal, 60),
    parent && `Subagent of ${shortSummary(parent.goal, 55) || parent.id}`,
  ].filter(Boolean);
  const status = recipients.length === 1 ? receiptLabels[recipients[0].state] : null;
  const source = run.turns?.find(turn => turn.id === item.source_turn);
  const replyAuthor = item.reply_author?.name;
  return <article className="mail-message" data-message={item.id} aria-current={focused || undefined}
    tabIndex={focused ? -1 : undefined} ref={focused ? detailRef : undefined}>
    <header className="mail-author">
      <span>
        <strong>{worker || author}</strong>
        {worker && author !== worker && <small>{author}</small>}
        {assignment.length > 0 && <small>{assignment.join(" · ")}</small>}
      </span>
      <Time at={item.at} />
    </header>
    <div className="mail-to">
      <span className="mail-to-label">To</span> {visibleRecipients.length
        ? visibleRecipients.map(({ identity }) => identity.worker || identityName(identity)).join(", ")
        : "Recipient unavailable"}
      {!!extra && <Button className="mail-more-recipients" type="button" variant="ghost" size="sm"
        aria-label={`Show ${extra} more recipients`} aria-controls={deliveryId} aria-expanded={showRecipients} onClick={() => setShowRecipients(true)}>+{extra}</Button>}
    </div>
    {item.reply_to && <RouteLink className="mail-reply-link" values={{message:item.reply_to}} onNavigate={onOpen} replace={inThread || replaceThread}>
      {replyAuthor ? `In reply to ${replyAuthor}` : "In reply to earlier message"}
    </RouteLink>}
    <Markdown className="mail-text">{item.text}</Markdown>
    <div className="mail-actions">
      {!inThread && (item.replies > 0 || item.reply_to) && (
        <RouteLink values={{message:item.id}} onNavigate={onOpen} replace={replaceThread}>
          {item.replies ? `${item.replies} ${item.replies === 1 ? "reply" : "replies"}` : "View thread"}
        </RouteLink>
      )}
      {source && <RouteLink className="mail-source" values={{...destination(run.id), tab:"activity", turn:source.id}} reset>Source turn</RouteLink>}
      {status && <span className="mail-receipt" data-state={recipients[0].state}>{status}</span>}
    </div>
    {recipients.length > 0 && <RecipientDetails id={deliveryId} {...{recipients, run}} open={showRecipients} onOpenChange={setShowRecipients} />}
  </article>;
}

function combinedMessages(...pages) {
  const byId = new Map(pages.flat().map(item => [item.id, item]));
  return [...byId.values()].sort((first, second) => second.sequence - first.sequence);
}

function useMessageHistory({ api, path, mailbox, revision, connected, selected }) {
  const [view, setView] = useState(null);
  const current = useRef(null);
  const [initialError, setInitialError] = useState("");
  const [paging, setPaging] = useState(false);
  const [retry, setRetry] = useState(0);
  const scroll = useRef(null);
  const nearBottom = useRef(true);
  const anchoredHeight = useRef(null);
  const pageRequest = useRef(null);
  const replace = next => {
    current.current = next;
    setView(next);
  };
  useEffect(() => () => pageRequest.current?.abort(), []);

  useEffect(() => {
    const request = new AbortController();
    const get = url => api(url, undefined, request.signal);
    setInitialError("");
    async function refresh() {
      try {
        const result = await get(path);
        if (request.signal.aborted) return;
        const previous = current.current;
        const first = previous?.messages[0]?.sequence;
        const added = result.messages.filter(message => first !== undefined && message.sequence > first);
        const sameWindow = result.messages.some(item => previous?.messages.some(old => old.id === item.id));
        // Preserve the reader's window across a large burst. The new page has a
        // different cursor so jumping to it starts a fresh, contiguous history.
        const pending = !!(previous?.messages.length && added.length && !sameWindow && !nearBottom.current);
        const keepHistory = pending || sameWindow;
        const incoming = new Set(result.messages.map(item => item.id));
        const olderIds = keepHistory ? previous.messages.filter(item => !incoming.has(item.id)).map(item => item.id) : [];
        const refreshes = [];
        while (olderIds.length) {
          refreshes.push(get(params(mailbox, [["ids", olderIds.splice(0, pageSize).join(",")]])));
        }
        const [receipts, focus] = await Promise.all([
          Promise.all(refreshes),
          selected ? get(`${mailbox}/${encodeURIComponent(selected)}`) : null,
        ]);
        if (request.signal.aborted) return;
        // Pagination could have finished while the refresh was in flight.
        const active = current.current;
        const earlier = keepHistory ? active.messages : [];
        replace({
          ...result,
          focused: focus,
          pending: pending ? result : null,
          known: active?.known ?? result.messages[0]?.sequence,
          next: keepHistory ? active.next : result.next,
          messages: combinedMessages(earlier, pending ? [] : result.messages, ...receipts.map(page => page.messages)),
        });
      } catch (problem) {
        if (!request.signal.aborted) setInitialError(problem.status === 404 && selected ? "Message unavailable." : problem.message);
      }
    }
    refresh();
    return () => request.abort();
  }, [api, path, mailbox, revision, connected, selected, retry]);

  useLayoutEffect(() => {
    const list = scroll.current;
    if (!list || !view?.messages.length) return;
    if (anchoredHeight.current != null) {
      list.scrollTop += list.scrollHeight - anchoredHeight.current;
      anchoredHeight.current = null;
    } else if (nearBottom.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [view?.messages.at(0)?.id, view?.messages.at(-1)?.id]);

  async function loadEarlier() {
    if (!current.current?.next || pageRequest.current) return;
    const request = new AbortController();
    pageRequest.current = request;
    setPaging(true);
    setInitialError("");
    try {
      const cursor = current.current.next;
      const result = await api(params(path, [["before", cursor]]), undefined, request.signal);
      if (request.signal.aborted || cursor !== current.current.next) return;
      // Preserve the visible position after older messages are prepended.
      nearBottom.current = false;
      anchoredHeight.current = scroll.current?.scrollHeight;
      replace({...current.current, next: result.next, messages: combinedMessages(result.messages, current.current.messages)});
    } catch (problem) {
      if (!request.signal.aborted) setInitialError(problem.message);
    } finally {
      if (pageRequest.current === request) {
        pageRequest.current = null;
        if (!request.signal.aborted) setPaging(false);
      }
    }
  }

  function trackPosition() {
    const node = scroll.current;
    nearBottom.current = node.scrollHeight - node.scrollTop - node.clientHeight < 32;
    if (nearBottom.current && !current.current?.pending && current.current?.messages[0]?.sequence !== current.current?.known) {
      replace({...current.current, known: current.current.messages[0].sequence});
    }
  }

  function jumpToLatest() {
    nearBottom.current = true;
    const latest = current.current.pending;
    if (latest) replace({...current.current, ...latest, pending: null, known: latest.messages[0]?.sequence});
    else {
      scroll.current.scrollTop = scroll.current.scrollHeight;
      trackPosition();
    }
    scroll.current?.focus({preventScroll:true});
  }

  const unseen = (view?.pending?.messages || view?.messages || []).filter(message => message.sequence > view?.known).length;
  return { view, scroll, trackPosition, jumpToLatest, unseen, paging, loadEarlier, initialError, retry: () => setRetry(n => n + 1) };
}

function HistoryBody({ history, label, empty, children }) {
  const { view, scroll, trackPosition, jumpToLatest, unseen, initialError, paging, loadEarlier, retry } = history;
  return <>
    {initialError && <div className="mail-error">
      <p role="alert">{initialError}</p>
      <Button variant="outline" size="sm" onClick={retry}>Try again</Button>
    </div>}
    {!view && !initialError && <Loading>Loading messages…</Loading>}
    {view && <div className="mail-scroll" role="region" tabIndex={0} aria-label={label} ref={scroll} onScroll={trackPosition}>
      {view.next && <Button className="mail-earlier" variant="outline" size="sm" disabled={paging} onClick={loadEarlier}>
        <ChevronUp aria-hidden="true" />Earlier messages
      </Button>}
      {paging && <Loading>Loading earlier messages…</Loading>}
      {children}
      {!view.messages.length && empty && <p className="mail-empty">{empty}</p>}
    </div>}
    <div className="mail-new" role="status">{unseen > 0 && (
      <Button variant="outline" size="sm" onClick={jumpToLatest}><ArrowDown aria-hidden="true" />
        {unseen === 1 ? "1 new message" : `${unseen} new messages`}
      </Button>
    )}</div>
  </>;
}

function Filters({ run, route, participants }) {
  const tasks = run.tasks || [];
  const rounds = [...new Set([...(run.turns || []).map(turn => turn.round), run.round].filter(Boolean))].sort((a, b) => b - a);
  const filter = (key, value) => changeRoute({[key]:value || null, message:null});
  return <div className="mail-filters" aria-label="Message filters" role="group">
    <NativeSelect aria-label="Filter by participant" value={route.participant || ""} onChange={event => filter("participant", event.target.value)}>
      <NativeSelectOption value="">All participants</NativeSelectOption>
      {route.participant && !participants.some(identity => identity.id === route.participant) &&
        <NativeSelectOption value={route.participant}>Selected agent</NativeSelectOption>}
      {participants.map(identity => <NativeSelectOption key={identity.id} value={identity.id}>{identityName(identity)}</NativeSelectOption>)}
    </NativeSelect>
    <NativeSelect aria-label="Filter by milestone" value={route.milestone || ""} onChange={event => filter("milestone", event.target.value)}>
      <NativeSelectOption value="">All milestones</NativeSelectOption>
      {route.milestone && !tasks.some(task => task.id === route.milestone) && <NativeSelectOption value={route.milestone}>Selected milestone</NativeSelectOption>}
      {tasks.map(task => <NativeSelectOption key={task.id} value={task.id}>{shortSummary(task.goal, 68) || task.id}</NativeSelectOption>)}
    </NativeSelect>
    {rounds.length > 1 && <NativeSelect aria-label="Filter by round" value={route.round || ""} onChange={event => filter("round", event.target.value)}>
      <NativeSelectOption value="">All rounds</NativeSelectOption>
      {rounds.map(round => <NativeSelectOption key={round} value={round}>Round {round}</NativeSelectOption>)}
    </NativeSelect>}
  </div>;
}

function Timeline({ path, mailbox, api, revision, connected, run, route, onOpen }) {
  const history = useMessageHistory({ api, path, mailbox, revision, connected });
  const messages = history.view?.messages || [];
  const participants = history.view?.participants || [];
  const filtered = route.participant || route.milestone || route.round;
  let previousDate = "";
  return <div className="mail-timeline">
    <Filters {...{run, route, participants}} />
    <HistoryBody history={history} label="Message timeline" empty={filtered ? "No messages match these filters." : "No agent messages yet."}>
      <ol className="mail-list">
        {[...messages].reverse().map(item => {
          const date = timestamp(item.at);
          const day = date && formatDate.format(date);
          const newDay = day && day !== previousDate;
          previousDate = day;
          return <li key={item.id}>
            {newDay && <p className="mail-date">{day}</p>}
            <Message item={item} run={run} focused={item.id === route.message} onOpen={onOpen} replaceThread={!!route.message} />
          </li>;
        })}
      </ol>
    </HistoryBody>
  </div>;
}

function ConnectionMap({ api, run, connected, onOpen, selected }) {
  const [edges, setEdges] = useState(null);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const request = new AbortController();
    api(`/runs/${encodeURIComponent(run.id)}/message-connections`, undefined, request.signal)
      .then(result => { if (!request.signal.aborted) { setEdges(result); setError(""); } })
      .catch(problem => { if (!request.signal.aborted) setError(problem.message); });
    return () => request.abort();
  }, [api, run.id, run.mail_revision, connected, retry]);
  return <section aria-label="Message map" className="mail-map">
    {error && <p role="alert">{error} <Button variant="outline" onClick={() => setRetry(n => n+1)}>Try again</Button></p>}
    {!edges && !error && <Loading>Loading connections…</Loading>}
    {edges?.length === 0 && <p>No agent messages yet.</p>}
    {[...(edges || [])].sort((a,b) => b.count-a.count).map(({sender,recipient,sender_name:from,recipient_name:to,count}) =>
      <RouteLink key={JSON.stringify([sender,recipient])} className="mail-edge" replace={selected} values={{agentA:sender,agentB:recipient,message:null}} onNavigate={onOpen}
        aria-label={`${from} to ${to}, ${count} ${count === 1 ? "message" : "messages"}. View conversation`}>
        <span>{from}</span><span className="mail-edge-line"><b>{count}</b><ArrowRight aria-hidden="true" /></span><span>{to}</span>
      </RouteLink>)}
  </section>;
}

function Relationship({ api, run, mailbox, revision, connected, route, close, onOpen }) {
  const path = params(mailbox, [["agent_a",route.agentA],["agent_b",route.agentB]]);
  const history = useMessageHistory({api,path,mailbox,revision,connected});
  const heading = useRef(null);
  useLayoutEffect(() => { heading.current?.focus({preventScroll:true}); }, []);
  const name = id => history.view?.participants?.find(person => person.id === id)?.name || (id === "coordinator" ? "Coordinator" : id.replace(/^worker:/, ""));
  return <section className="mail-thread" aria-label="Agent conversation">
    <header><Button variant="ghost" size="sm" onClick={close}><ArrowLeft aria-hidden="true"/>Back to map</Button>
      <h2 ref={heading} tabIndex={-1}>{name(route.agentA)} ↔ {name(route.agentB)}</h2></header>
    <HistoryBody history={history} label="Conversation messages" empty="No messages between these agents.">
      <ol className="mail-list">{[...(history.view?.messages || [])].reverse().map(item =>
        <li key={item.id}><Message {...{item,run,onOpen}}/></li>)}</ol>
    </HistoryBody>
  </section>;
}

function Thread({ api, run, mailbox, revision, connected, selected, close, onOpen, backLabel }) {
  const path = `${mailbox}/${encodeURIComponent(selected)}/thread`;
  const history = useMessageHistory({ api, path, mailbox, revision, connected, selected });
  const heading = useRef(null);
  const root = history.view?.root;
  const focus = history.view?.focused;
  const replies = history.view?.messages || [];
  const focusOnArrival = useRef(true);
  const messageRef = useRef(null);
  useLayoutEffect(() => {
    heading.current?.focus({preventScroll:true});
  }, []);
  useLayoutEffect(() => {
    if (focusOnArrival.current && messageRef.current) {
      focusOnArrival.current = false;
      messageRef.current.focus();
    }
  }, [focus?.id]);
  const pinned = focus && focus.id !== root.id && !replies.some(reply => reply.id === focus.id);
  return <section className="mail-thread" aria-label="Message thread">
    <header>
      <Button variant="ghost" size="sm" onClick={close}><ArrowLeft aria-hidden="true" />{backLabel}</Button>
      <h2 ref={heading} tabIndex={-1}>Thread</h2>
    </header>
    <HistoryBody history={history} label="Thread messages">
      {root && <Message item={root} run={run} focused={root.id === selected} detailRef={messageRef} inThread onOpen={onOpen} />}
      {pinned && <Message item={focus} run={run} focused detailRef={messageRef} inThread onOpen={onOpen} />}
      <ol className="mail-list">
        {[...replies].reverse().map(item => <li key={item.id}>
          <Message item={item} run={run} focused={item.id === selected} detailRef={messageRef} inThread onOpen={onOpen} />
        </li>)}
      </ol>
    </HistoryBody>
  </section>;
}

export default function AgentMessages({ run, route, api, connected }) {
  const mailbox = `/runs/${encodeURIComponent(run.id)}/messages`;
  const query = Object.entries({participant: route.participant, milestone: route.milestone, round: route.round})
    .filter(([, value]) => value);
  const path = params(mailbox, query);
  const revision = run.mail_revision;
  const focusReturn = useRef(null);
  const heading = useRef(null);
  const wasOpen = useRef(false);
  const pair = route.mailView === "map" && !!route.agentA && !!route.agentB;
  const panelOpen = pair || !!route.message;
  const rememberTrigger = element => {
    if (!panelOpen) focusReturn.current = element;
  };
  useLayoutEffect(() => {
    if (!panelOpen && wasOpen.current) {
      (focusReturn.current?.isConnected ? focusReturn.current : heading.current)?.focus({preventScroll:true});
      focusReturn.current = null;
    }
    wasOpen.current = panelOpen;
  }, [panelOpen]);

  return <section className="run-messages" aria-label="Agent messages" data-thread={panelOpen}>
    <div className="mail-main">
      <h2 ref={heading} tabIndex={-1}>Agent messages</h2>
      <div className="mail-layout" role="group" aria-label="Message view">
        <Button size="sm" variant="outline" aria-pressed={route.mailView !== "map"} onClick={() => changeRoute({mailView:null,message:null,agentA:null,agentB:null})}><List/>Timeline</Button>
        <Button size="sm" variant="outline" aria-pressed={route.mailView === "map"} onClick={() => changeRoute({mailView:"map",message:null,agentA:null,agentB:null})}><Network/>Map</Button>
      </div>
      {route.mailView === "map" ? <ConnectionMap selected={panelOpen} {...{api,run,connected}} onOpen={rememberTrigger}/> : <Timeline key={path} {...{ path, mailbox, api, revision, connected, run, route }} onOpen={rememberTrigger} />}
    </div>
    {pair && !route.message && <Relationship key={JSON.stringify([route.agentA,route.agentB])} {...{api,run,mailbox,revision,connected,route}}
      close={() => focusReturn.current ? window.history.back() : changeRoute({agentA:null,agentB:null}, {replace:true})} onOpen={rememberTrigger}/>}
    {!!route.message && <Thread key={route.message} backLabel={pair ? "Back to conversation" : "Back to messages"} {...{ mailbox, api, revision, connected, run }} selected={route.message}
      close={() => focusReturn.current ? window.history.back() : changeRoute({message:null}, {replace:true})} onOpen={rememberTrigger} />}
  </section>;
}

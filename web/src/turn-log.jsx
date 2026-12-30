import { Disclosure } from "./disclosure";
import React, { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, ChevronsLeft, Pause, Play } from "lucide-react";
import { Button } from "./components/ui/button";
import { Loading } from "./status";
import { LogBody, messageRows } from "./evidence";
import "./turn-log.css";

const absoluteTime = new Intl.DateTimeFormat(undefined, {
  year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit",
});
const tokenFormat = new Intl.NumberFormat();
const relativeTime = new Intl.RelativeTimeFormat(undefined, { numeric: "always" });
export function LogTime({ at, now }) {
  const date = new Date(at);
  if (at == null || !Number.isFinite(date.getTime())) return <small>Time unavailable</small>;
  const seconds = Math.max(0, Math.floor((now - date.getTime()) / 1000));
  const [unit, divisor] = seconds < 60 ? ["second", 1] : seconds < 3600 ? ["minute", 60] :
    seconds < 86400 ? ["hour", 3600] : ["day", 86400];
  return <time dateTime={date.toISOString()} title={date.toString()}>
    {absoluteTime.format(date)} <span>· {seconds < 5 ? "just now" : relativeTime.format(-Math.floor(seconds/divisor),unit)}</span>
  </time>;
}

export function TurnLog({ api, path, running, view, child, onRead, unavailable = false }) {
  const [trail, setTrail] = useState([null]);
  const [page, setPage] = useState(null);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [now, setNow] = useState(Date.now);
  const viewport = useRef(null);
  const reading = useRef(false);
  const [selected, setSelected] = useState(null);
  const [newest, setNewest] = useState(null);
  const before = trail.at(-1);
  const anchored = before != null || reading.current;
  const following = running && !anchored;
  const observeLatest = trail.length === 1 || selected != null;
  const current = page?.before === before ? page : null;
  const anchorEnd = trail[0] ?? current?.end;
  const newerAvailable = current && anchored && newest?.end > anchorEnd;

  useEffect(() => {
    const clock = setInterval(() => setNow(Date.now()), 10000);
    return () => clearInterval(clock);
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    let timer, known;
    async function read(cursor) {
      const query = new URLSearchParams();
      if (view) query.set("view", view);
      if (child) query.set("child", child);
      if (cursor != null) query.set("before", cursor);
      if (known != null) query.set("known", known);
      try {
        const data = await api(path + "?" + query, undefined, controller.signal);
        if (controller.signal.aborted) return;
        if (!data.unchanged) {
          known = data.entries.some(row => row.line != null && row.at == null) && running ? undefined : data.end;
          const next = {...data, before: cursor};
          if (cursor == null) setNewest(next);
          if (cursor === before && (!reading.current || cursor != null)) setPage(next);
        } else if (cursor === before) {
          setPage(current => current && current.reasoning_tokens !== data.reasoning_tokens ?
            { ...current, reasoning_tokens: data.reasoning_tokens } : current);
        }
        setNow(Date.now());
        setError("");
      } catch (e) {
        if (controller.signal.aborted) return;
        setError(e.message);
        if (cursor != null) return;
      }
      if (observeLatest && !controller.signal.aborted) {
        if (cursor != null) known = undefined;
        if (running) timer = setTimeout(() => read(null), 2000);
        else if (cursor != null) void read(null);
      }
    }
    setError("");
    read(before);
    return () => { controller.abort(); clearTimeout(timer); };
  }, [api, path, before, observeLatest, retry, running, view, child]);

  function navigate(next) {
    reading.current = false;
    setSelected(null);
    setTrail(next);
    viewport.current?.scrollTo(0, 0);
  }
  function latest() {
    navigate([null]);
    if (newest) setPage(newest);
  }
  function anchor(event) {
    const row = event.target.closest("[data-record]");
    if (!row) return;
    reading.current = true;
    setSelected(row.dataset.record);
    onRead?.();
  }
  function freeze() {
    if (current && before == null) {
      setPage({ ...current, before: current.end });
      setTrail([current.end]);
    }
  }
  function older() {
    const anchors = before == null ? [current.end] : trail;
    navigate([...anchors, current.older]);
  }
  return <section aria-label="Turn log" className="paged-log">
    <nav className="log-controls" aria-label="Log pages">
      <div>
        <Button size="sm" variant="outline" disabled={before == null && !reading.current} onClick={latest}><ChevronsLeft/> Latest</Button>
        <Button size="sm" variant="outline" disabled={trail.length < 2} onClick={() => navigate(trail.slice(0,-1))}><ChevronLeft/>Newer</Button>
        <Button size="sm" variant="outline" disabled={current?.older == null} onClick={older}>Older<ChevronRight/></Button>
      </div>
      {running && <Button size="sm" variant="ghost" disabled={!current} onClick={following ? freeze : latest}>
        {following ? <Pause/> : <Play/>}{following ? "Pause updates" : "Go live"}
      </Button>}
    </nav>
    <div className="log-page-label" role="status">
      <span>Page {trail.length} · Newest first{running && current && !error && (following ? " · Live" : " · Paused")}</span>
      {(running || newerAvailable) && <Button size="sm" variant="outline" className="new-log-output"
        style={{visibility:newerAvailable ? "visible" : "hidden"}} onClick={latest}>Show newer output</Button>}
      {current?.reasoning_tokens != null && <span>{tokenFormat.format(current.reasoning_tokens)} reasoning tokens</span>}
    </div>
    {error && <p role="alert">{error} <Button variant="outline" onClick={() => setRetry(n => n + 1)}>Try again</Button></p>}
    {!current && !error && <Loading>Loading turn log…</Loading>}
    <div className="log-messages" ref={viewport} tabIndex={0} role="region" aria-label="Log messages"
      onFocusCapture={anchor} onPointerDownCapture={anchor} onClick={event => {
        if (!event.target.closest("a,button,input") && !window.getSelection()?.toString()) {
          event.target.closest("[data-record]")?.focus({preventScroll:true});
        }
      }} onScroll={e => {
        if (following && e.currentTarget.scrollTop > 80) { reading.current = true; setSelected(value => value ?? "scroll"); onRead?.(); }
      }}>
      {current && !current.entries.length && !unavailable && <p>No output recorded for this turn.</p>}
      {current?.entries.map(record => {
        if (view === "raw") return <article className="log-event raw-log-line" key={record.id} data-record={record.id} aria-current={selected === String(record.id) || undefined} tabIndex={0}>
          <LogTime at={record.at} now={now} /><pre>{record.line}</pre>
        </article>;
        const rows = messageRows(record, view === "output");
        if (!rows.length) return null;
        const important = rows.some(row => /^(Agent|Text|Message|Result|Error|Standard error|Output)$/i.test(row.title) || (row.title === "Exit code" && row.body !== "0"));
        return <article key={record.id} data-record={record.id} aria-current={selected === String(record.id) || undefined} tabIndex={-1} className="log-event">
          <Disclosure defaultOpen={important} title={<><strong title={rows[0].title}>{rows[0].title}</strong><LogTime at={record.at} now={now}/></>}>
          {rows.map(({title,body,kind},i) => <React.Fragment key={i}>
            {i>0 && <h5>{title}</h5>}<LogBody body={body} kind={kind}/>
          </React.Fragment>)}
        </Disclosure></article>;
      })}
    </div>
  </section>;
}

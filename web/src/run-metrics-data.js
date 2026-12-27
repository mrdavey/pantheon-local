import { useCallback, useEffect, useMemo, useState } from "react";
import { useRunRefresh } from "./run-page";

// The dashboard and Metrics use the same incremental receipts, including legacy turn timing.
export function useRunMetrics(run, api, paused = false) {
  const [data, setData] = useState(null);
  const [error, setError] = useState("");
  const ended = ["landed", "stopped"].includes(run.state);
  const turnCount = run.turns?.length || 0;
  const working = run.turns?.some((t) => t.state === "running") || false;
  const terminal = ended && !working;
  const store = useMemo(() => ({ merged: new Map(), cursor: 0 }), [run.id, run.pricing_revision]);
  const read = useCallback(async signal => {
    if (paused) return;
    try {
      const reply = await api(`/runs/${run.id}/metrics?from=${store.cursor}`, undefined, signal);
      if (signal.aborted) return;
      for (const turn of reply.turns) store.merged.set(turn.id, turn);
      store.cursor = reply.next;
      setData({ turns: [...store.merged.values()], settledTokens: reply.settled_tokens, now: Date.now() });
      setError("");
    } catch (e) {
      if (!signal.aborted) setError(e.message);
    }
  }, [api, run.id, paused, store]);
  const refresh = useRunRefresh(read, `${run.state}:${turnCount}`, working && !paused ? 2500 : 0);
  const turns = data?.turns || [];
  const live = !ended && (run.turns?.some(t => t.state === "running" && t.role !== "pricing") ||
    (["planning", "working", "evaluating", "repairing"].includes(run.state) &&
      !run.tasks?.slice(run.task_start || 0).some(t => ["blocked", "question"].includes(t.state))));
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!live || paused) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [live, paused]);
  const bounds = useMemo(() => {
    let first = Date.parse(run.started) || Infinity,
      last = 0, firstSample = Infinity, lastSample = 0;
    for (const t of data?.turns || []) {
      if (t.samples.length) {
        firstSample = Math.min(firstSample, t.samples[0].at);
        lastSample = Math.max(lastSample, t.samples.at(-1).at);
      }
      if (t.role === "pricing") continue;
      if (t.started) {
        first = Math.min(first, t.started);
        last = Math.max(last, t.started);
      }
      if (t.finished) last = Math.max(last, t.finished);
      if (t.samples.length) {
        first = Math.min(first, t.samples[0].at);
        last = Math.max(last, t.samples.at(-1).at);
      }
    }
    const endedAt =
      run.state === "landed"
        ? Date.parse(run.selection?.landed_at)
        : run.state === "stopped"
          ? Date.parse(run.stopped_at)
          : null;
    const end = live
      ? (paused ? data?.now : now) || Date.now()
      : endedAt || Math.max(last, Number.isFinite(first) ? first : 0);
    first = Math.min(first, end);
    // A price lookup or follow-up chat can settle after the run clock stops.
    return { first, end, usageStart: Math.min(first, firstSample), usageEnd: Math.max(end, lastSample) };
  }, [data, run, now, live, paused]);
  function retryMetrics() {
    setError("");
    refresh();
  }
  return { data, error, terminal, turns, bounds, retryMetrics };
}

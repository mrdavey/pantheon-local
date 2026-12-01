import { useEffect, useMemo, useRef, useState } from "react";

// The dashboard and Metrics use the same incremental receipts, including legacy turn timing.
export function useRunMetrics(run, api, paused = false) {
  const [data, setData] = useState(null);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const terminal =
    ["landed", "stopped"].includes(run.state) && !run.turns?.some((t) => t.state === "running");
  const turnCount = run.turns?.length || 0;
  const working = run.turns?.some((t) => t.state === "running") || false;
  const cache = useRef({ merged: new Map(), cursor: 0 });
  useEffect(() => {
    if (paused) return;
    const controller = new AbortController();
    const store = cache.current;
    if (store.pricing !== run.pricing_revision) {
      store.pricing = run.pricing_revision;
      store.cursor = 0;
      store.merged.clear();
    }
    let timer;
    async function update() {
      try {
        const reply = await api(`/runs/${run.id}/metrics?from=${store.cursor}`, undefined, controller.signal);
        if (controller.signal.aborted) return;
        for (const turn of reply.turns) store.merged.set(turn.id, turn);
        store.cursor = reply.next;
        setData({ turns: [...store.merged.values()], settledTokens: reply.settled_tokens, now: Date.now() });
        setError("");
      } catch (e) {
        if (!controller.signal.aborted) setError(e.message);
      }
      if (working && !controller.signal.aborted) timer = setTimeout(update, 2500);
    }
    update();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [api, run.id, paused, terminal, retry, turnCount, working, run.state, run.pricing_revision]);
  const turns = data?.turns || [];
  const live = !terminal && (run.turns?.some(t => t.state === "running" && t.role !== "pricing") ||
    (["planning", "working", "evaluating", "repairing"].includes(run.state) &&
      !run.tasks?.slice(run.task_start || 0).some(t => t.state === "blocked")));
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!live || paused) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [live, paused]);
  const bounds = useMemo(() => {
    let first = Date.parse(run.started) || Infinity,
      last = 0;
    for (const t of data?.turns || []) {
      if (t.role === "pricing") continue;
      if (t.started) {
        first = Math.min(first, t.started);
        last = Math.max(last, t.started);
      }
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
    return { first, end };
  }, [data, run, now, live, paused]);
  function retryMetrics() {
    setError("");
    setRetry(n => n + 1);
  }
  return { data, error, terminal, turns, bounds, retryMetrics };
}

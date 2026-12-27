import { useCallback, useEffect, useRef, useState } from "react";

// Replace a request when its query changes. For a newer revision of the same
// query, finish the current read and catch up once, even during bursts.
export function useRunRefresh(read, revision, pollMs = 0) {
  const refresh = useRef(null);
  const interval = useRef(pollMs);
  useEffect(() => {
    const controller = new AbortController();
    let reading = false;
    let dirty = false;
    let timer;
    refresh.current = async () => {
      if (reading) {
        dirty = true;
        return;
      }
      clearTimeout(timer);
      reading = true;
      try {
        do {
          dirty = false;
          await read(controller.signal);
        } while (dirty && !controller.signal.aborted);
      } finally {
        reading = false;
        if (interval.current && !controller.signal.aborted) timer = setTimeout(refresh.current, interval.current);
      }
    };
    return () => {
      controller.abort();
      clearTimeout(timer);
      refresh.current = null;
    };
  }, [read]);
  useEffect(() => {
    // Starting or stopping polling does not invalidate a response for this query.
    interval.current = pollMs;
    refresh.current?.();
  }, [read, pollMs, revision]);
  return () => refresh.current?.();
}

export function useRunPage(api, path, revision, pollMs) {
  const [result, setResult] = useState(null);
  const read = useCallback(async signal => {
    try {
      const data = await api(path, undefined, signal);
      if (!signal.aborted) setResult({ path, data });
    } catch (problem) {
      if (!signal.aborted) {
        setResult(current => ({ path, data: current?.path === path ? current.data : null, error: problem.message }));
      }
    }
  }, [api, path]);
  const refresh = useRunRefresh(read, revision, pollMs);
  const current = result?.path === path ? result : null;
  return {
    data: current?.data ?? null,
    error: current?.error ?? "",
    retry: () => {
      setResult(previous => previous?.path === path ? { ...previous, error: "" } : previous);
      refresh();
    },
  };
}

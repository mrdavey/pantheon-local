import { useCallback, useEffect, useRef, useState } from "react";

// Replace a request when its query changes. For a newer revision of the same
// query, finish the current read and catch up once, even during bursts.
export function useRunRefresh(read, revision, pollMs = 0) {
  const refresh = useRef(null);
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
        if (pollMs && !controller.signal.aborted) timer = setTimeout(refresh.current, pollMs);
      }
    };
    return () => {
      controller.abort();
      clearTimeout(timer);
      refresh.current = null;
    };
  }, [read, pollMs]);
  useEffect(() => { refresh.current?.(); }, [read, pollMs, revision]);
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

import React, { useEffect, useMemo, useState } from "react";
import { ArrowDown, ArrowUp, ChevronsUpDown } from "lucide-react";
import { Button } from "./components/ui/button";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "./components/ui/table";
import { Loading, Status, statusLabel } from "./status";
import { changeRoute } from "./navigation";
import { MilestoneRetry } from "./milestone-retry";

const headings = { milestone: "Milestone", owner: "Owner", status: "Status", completed: "Completed" };
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function milestoneSort(route) {
  const column = Object.hasOwn(headings, route.taskSort) ? route.taskSort : "milestone";
  const descending = route.taskOrder === "desc";
  function sortBy(key) {
    const desc = column === key ? !descending : key === "completed";
    changeRoute({taskSort:key, taskOrder:desc ? "desc" : "asc"});
  }
  return { headings, column, descending, sortBy };
}

export function MilestoneTable({ run, tasks, api, act, busy, onSelect, card, question, sort }) {
  const { column, descending, sortBy } = sort;
  const [receipts, setReceipts] = useState({});
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(""),
    [retry, setRetry] = useState(0);
  const finished = useMemo(
    () => new Map((run.turns || []).filter((t) => t.role === "worker").map((t) => [t.task, t.finished])),
    [run.turns],
  );
  const missing = tasks
    .filter((t) => t.state === "committed" && t.completed_at == null && finished.get(t.id) == null)
    .map((t) => t.id)
    .join(",");
  useEffect(() => {
    setLoading(Boolean(missing));
    setError("");
    if (!missing) return;
    const controller = new AbortController();
    api("/runs/" + run.id + "/milestones/completions", undefined, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) {
          setReceipts(data);
          setError("");
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) setError(e.message);
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [api, run.id, missing, retry]);
  const rows = tasks.map((task, index) => ({
    task,
    milestone: index,
    owner: task.worker || "",
    status: statusLabel(task.state),
    completed:
      task.state === "committed" ? (task.completed_at ?? finished.get(task.id) ?? receipts[task.id]) : null,
  }));
  rows.sort((a, b) => {
    const x = a[column], y = b[column];
    if (x == null || y == null) return Number(x == null) - Number(y == null);
    return (typeof x === "number" ? x - y : collator.compare(x, y)) * (descending ? -1 : 1);
  });
  return (
    <>
      {loading && <Loading top>Loading completion dates…</Loading>}
      {error && missing && (
        <p role="alert">
          {error}{" "}
          <Button variant="outline" onClick={() => setRetry((n) => n + 1)}>
            Reload completion dates
          </Button>
        </p>
      )}
      <Table aria-label="Milestones" className="milestone-table">
        <TableHeader>
          <TableRow>
            {Object.entries(headings).map(([key, label]) => {
              const active = column === key;
              const Icon = active ? (descending ? ArrowDown : ArrowUp) : ChevronsUpDown;
              return (
                <TableHead
                  key={key}
                  scope="col"
                  aria-sort={active ? (descending ? "descending" : "ascending") : "none"}
                >
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => sortBy(key)}
                  >
                    {label}
                    <Icon />
                  </Button>
                </TableHead>
              );
            })}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map(({ task, completed }) => (
            <TableRow
              key={task.id}
              className="open-row"
              onClick={(event) => {
                if (event.currentTarget.contains(event.target) && !event.target.closest("button,a,form")) {
                  event.currentTarget.querySelector("[data-task]").focus({ preventScroll: true });
                  onSelect(task.id);
                }
              }}
            >
              <TableCell>
                {card(task)}
                {task.question && task.state === "question" && !run.project && question(task)}
              </TableCell>
              <TableCell>{task.worker}</TableCell>
              <TableCell>
                <Status state={task.state} />
                <MilestoneRetry {...{run, task, act, busy}} compact />
              </TableCell>
              <TableCell>
                {completed == null ? (
                  <span
                    className="muted"
                    aria-label={task.state === "committed" ? "Completion time unavailable" : "Not completed"}
                  >
                    —
                  </span>
                ) : (
                  <time
                    dateTime={new Date(completed).toISOString()}
                    title={new Date(completed).toLocaleString()}
                  >
                    {dateFormat.format(completed)}
                  </time>
                )}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </>
  );
}

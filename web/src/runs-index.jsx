import React from "react";
import { ArrowDown, ArrowUp, ChevronsUpDown, Folder, Plus, Search, SearchX, Users } from "lucide-react";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { NativeSelect, NativeSelectOption } from "./components/ui/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "./components/ui/table";
import { RunFamily } from "./run-family";
import { FilterChips } from "./filter-chips";
import { runProjectPath, runTitle } from "./run-summary";
import { runStatus, Status, statusLabel } from "./status";
import { changeRoute, destination } from "./navigation";
import "./runs-index.css";

const headings = {
  title: "Run",
  state: "Status",
  milestones: "Completed",
  tokens: "Settled tokens",
  started: "Started",
};
const compareText = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const date = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

const groups = { active: "Active", waiting: "Waiting", landed: "Landed", stopped: "Stopped" };
function groupOf(status) {
  if (status === "landed" || status === "stopped") return status;
  if (["question", "blocked", "milestone-blocked", "budget", "review"].includes(status)) return "waiting";
  return "active";
}

export default function RunsIndex({ runs, navigate, route }) {
  const column = Object.hasOwn(headings, route.sort) ? route.sort : "started";
  const descending = route.order === "desc" || (route.order !== "asc" && column === "started");
  function sortBy(key) {
    const desc = column === key ? !descending : ["started", "tokens", "milestones"].includes(key);
    changeRoute({ sort:key, order:desc ? "desc" : "asc" });
  }
  const query = route.q || "";
  const search = query.trim().toLowerCase();
  const status = route.status || "";
  const group = !status && Object.hasOwn(groups, route.group) ? route.group : "";
  const counts = { active: 0, waiting: 0, landed: 0, stopped: 0 };
  const allRows = runs.map((run) => {
    const tasks = run.tasks || [];
    const status = runStatus(run);
    const group = groupOf(status);
    counts[group]++;
    return {
      run,
      title: runTitle(run),
      project: runProjectPath(run),
      status,
      group,
      state: statusLabel(status),
      milestones: tasks.filter((t) => t.state === "committed").length,
      total: tasks.filter(t => !["abandoned", "superseded"].includes(t.state)).length,
      tokens: run.tokens,
      started: Date.parse(run.started) || null,
    };
  });
  const statuses = [...new Set(allRows.map((row) => row.status))];
  // Keep the selected status available when a live update removes its last matching run.
  if (status && !statuses.includes(status)) statuses.push(status);
  statuses.sort((a, b) => compareText.compare(statusLabel(a), statusLabel(b)));
  const rows = allRows
    .filter(
      (row) =>
        (!group || row.group === group) && (!status || row.status === status) &&
        [row.title, row.project, row.run.id].some((value) => value.toLowerCase().includes(search)),
    )
    .sort((a, b) => {
      const x = a[column],
        y = b[column];
      if (x == null || y == null) return Number(x == null) - Number(y == null);
      return (typeof x === "number" ? x - y : compareText.compare(x, y)) * (descending ? -1 : 1);
    });
  return (
    <section className="runs-index">
      <header>
        <h1 tabIndex={-1}>Runs <span className="run-total" aria-live="polite">{search || status || group ? rows.length + " / " : ""}{runs.length}</span></h1>
        <Button className="primary" onClick={() => navigate("")}>
          <Plus />
          New run
        </Button>
      </header>
      <div className="run-tools">
        <div className="run-groups" role="group" aria-label="Run groups">
          {[["", "All"], ...Object.entries(groups)].map(([key, label]) =>
            <Button variant="ghost" key={key} aria-label={label} aria-pressed={!status && group === key}
              onClick={() => changeRoute({group: key, status: null})}>
              {label}{key && <span>{counts[key]}</span>}
            </Button>)}
        </div>
        <div className="run-filters">
          <div className="run-search"><Search aria-hidden="true"/>
            <Input
              type="search"
              aria-label="Search runs by name or project"
              placeholder="Search runs…"
              value={query}
              onChange={(event) => {
                const q = event.target.value;
                changeRoute({ q }, { replace: !!query && !!q });
              }}
            />
          </div>
          <NativeSelect
            aria-label="Run status"
            value={status}
            onChange={(event) => changeRoute({ status: event.target.value, group: null })}
          >
            <NativeSelectOption value="">All statuses</NativeSelectOption>
            {statuses.map((value) => (
              <NativeSelectOption key={value} value={value}>
                {statusLabel(value)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
      </div>
      <FilterChips
        filters={[
          ["q", "Search", query],
          ["status", "Status", statusLabel(status)],
        ]}
        onRemove={(key) => changeRoute({ [key]: null })}
      />
      {rows.length > 0 && <div className="compact-sort">
        <span>Sort by</span>
        <NativeSelect aria-label="Sort runs by" value={column} onChange={event => sortBy(event.target.value)}>
          {Object.entries(headings).map(([key, label]) =>
            <NativeSelectOption key={key} value={key}>{label}</NativeSelectOption>)}
        </NativeSelect>
        <Button variant="ghost" aria-label={descending ? "Sort ascending" : "Sort descending"}
          onClick={() => sortBy(column)}>
          {descending ? <ArrowDown/> : <ArrowUp/>}
        </Button>
      </div>}
      {rows.length > 0 && (
        <Table aria-label="All runs">
          <TableHeader>
            <TableRow>
              {Object.entries(headings).map(([key, label]) => {
                const active = column === key,
                  Icon = active ? (descending ? ArrowDown : ArrowUp) : ChevronsUpDown;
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
            {rows.map((row) => (
              <TableRow
                key={row.run.id}
                className="open-row"
                onClick={(e) => {
                  if (!e.target.closest("a")) navigate(row.run.id);
                }}
              >
                <TableCell>
                  <a
                    href={"?" + new URLSearchParams(destination(row.run.id))}
                    onClick={(e) => {
                      if (!e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey) {
                        e.preventDefault();
                        navigate(row.run.id);
                      }
                    }}
                  >
                    {row.title}
                  </a>
                  <small className="run-context">
                    <span title={row.project}><Folder aria-hidden="true"/>{row.project.split("/").filter(Boolean).at(-1) || row.project}</span>
                    {!!row.run.input?.workers?.length && <span><Users aria-hidden="true"/>{row.run.input.workers.join(", ")}</span>}
                  </small>
                  <RunFamily run={row.run} runs={runs} compact/>
                </TableCell>
                <TableCell>
                  <Status run={row.run} state={row.run.state} />
                </TableCell>
                <TableCell className="run-completion">
                  {row.total ? <span>
                    <span className="run-meter" aria-hidden="true"><i style={{width: (100 * row.milestones / row.total) + "%"}}/></span>
                    {row.milestones} / {row.total}<span className="mobile-unit"> milestones</span>
                  </span> : <span className="no-progress">No milestones</span>}
                </TableCell>
                <TableCell>{row.tokens?.toLocaleString() ?? "—"}<span className="mobile-unit"> tokens</span></TableCell>
                <TableCell>
                  {row.started ? <time dateTime={row.run.started}>{date.format(row.started)}</time> : "—"}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {rows.length === 0 && <section className="empty-runs">
        <SearchX aria-hidden="true"/>
        <p role="status">No runs match these filters.</p>
        <Button variant="outline" onClick={() => changeRoute({q:null, group:null, status:null})}>Clear filters</Button>
      </section>}
    </section>
  );
}

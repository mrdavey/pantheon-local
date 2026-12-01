import React from "react";
import { GitBranch } from "lucide-react";
import { Disclosure } from "./disclosure";
import { runDestination } from "./navigation";
import { RouteLink } from "./route-link";
import { runTitle } from "./run-summary";

function origin(run) {
  const source = run.input?.verification_of || run.input?.followup_of;
  return typeof source?.run === "string" && source.run ? source : null;
}

export function RunFamily({ run, runs, compact }) {
  const source = origin(run);
  const parent = source && runs.find(item => item.id === source.run);
  const children = compact ? [] : runs.filter(item => origin(item)?.run === run.id);
  if (!source && !children.length) return null;
  return <div className="run-family">
    {source && <span><GitBranch aria-hidden="true"/> {run.input.verification_of ? "Bug check of " : "Follow-up to "}
      {parent ? <RouteLink reset values={runDestination(parent.id, "dashboard")}>{runTitle(parent)}</RouteLink> : `Removed run ${source.run.slice(0,8)}`}
    </span>}
    {!!children.length && <Disclosure title={`Related runs (${children.length})`}>
      <ul>{children.map(child => <li key={child.id}><RouteLink reset values={runDestination(child.id, "dashboard")}>{runTitle(child)}</RouteLink></li>)}</ul>
    </Disclosure>}
  </div>;
}

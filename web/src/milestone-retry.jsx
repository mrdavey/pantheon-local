import React from "react";
import { Button } from "./components/ui/button";
import { ConfirmAction } from "./dialog";
import { canRetryMilestone, overTokenTarget } from "./run-summary";

// A normal retry keeps the budget. Continuing past it changes the entire run.
export function MilestoneRetry({ run, task, act, busy, compact = false }) {
  if (!canRetryMilestone(run, task)) return null;
  const button = {className:"milestone-retry", size:compact ? "sm" : "default", variant:compact ? "ghost" : "outline", disabled:busy};
  const command = {kind:"resume", task:task.id};
  if (!overTokenTarget(run)) {
    return <Button {...button} onClick={() => act(command)}>Retry milestone</Button>;
  }
  return <ConfirmAction {...button} key={run.input.token_target} trigger="Retry milestone"
    title="Remove the token target?" action="Remove target and retry"
    submit={onError => act({...command, tokens:0}, onError)}>
    <p>Retrying this milestone removes the token target for the entire run.</p>
  </ConfirmAction>;
}

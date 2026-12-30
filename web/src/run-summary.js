import { fromMarkdown } from "mdast-util-from-markdown";
import { toString } from "mdast-util-to-string";

// Buttons and headings need only the visible words, including inline code and link labels.
function plainText(value) {
  return /[`*_~\[<>#!]/.test(value)
    ? toString(fromMarkdown(value), { includeHtml: false }).trim()
    : value;
}

// Older runs and runs awaiting their first coordinator turn only have a brief.
export function runTitle(run, { truncate = true } = {}) {
  const goal = (run.input?.prompt || run.brief || "").split(/\r?\n/).map((line) => line.trim()
    .replace(/^#+\s*/, "").replace(/^(?:goal|objective|task|brief)\s*(?::\s*|$)/i, ""))
    .find(Boolean);
  const displayName = run.title_edited ? run.title : plainText(run.title || goal || "");
  const title = (displayName || "Untitled run").replace(/\s+/g, " ").trim();
  return truncate ? shortRunTitle(title) : title;
}

export function shortRunTitle(title) {
  const chars = Array.from(title);
  if (chars.length <= 80) return title;
  const prefix = chars.slice(0, 79).join("");
  return (prefix.replace(/\s+\S*$/, "") || prefix) + "…";
}

export function runProjectPath(run) {
  const { Root, Subdir } = run.repo || {};
  if (!Root) return run.input?.path || "";
  return Subdir && Subdir !== "." ? Root.replace(/\/$/, "") + "/" + Subdir : Root;
}

export function runInitials(title) {
  const words = title.match(/[\p{L}\p{N}]+/gu) || [title];
  return words.slice(0, 2).map(word => Array.from(word)[0]).join("").toUpperCase();
}

export function blockedTasks(run) {
  if (run.state === "working" || run.state === "blocked") {
    return (run.tasks || []).slice(run.task_start || 0).filter((task) => task.state === "blocked");
  }
  if (run.state === "evaluating" || run.state === "review") {
    return (run.tasks || []).slice(run.task_start || 0).filter((task) => task.state === "blocked" && task.conflict);
  }
  return [];
}

export function inboxItems(run) {
  const questions = run.inbox || [];
  // An active coordinator owns each worker failure until its review needs help.
  const blocked = blockedTasks(run).filter(task => !run.project || run.observer_error || !task.failure_observation)
    .filter(task => !questions.some(q => q.state === "open" && q.tasks?.includes(task.id)));
  return [
    ...questions.map(issue => ({run, issue, type:"question"})),
    ...blocked.map(issue => ({run, issue, type:"milestone"})),
  ];
}

export function activeInboxItem({issue, type}) {
  return !issue.inbox_dismissed && (type !== "question" || issue.state === "open");
}

export function overTokenTarget(run) {
  return run.state === "budget" || ((run.input?.token_target || 0) > 0 && (run.tokens || 0) >= run.input.token_target);
}

export function canPauseRelease(release) {
  return ["queued", "building", "built", "reading-baseline", "staged"].includes(release?.state);
}

export function suiteInUse(run) {
  return (run.turns || []).some(turn => turn.state === "running" &&
    (turn.role === "eval" || (turn.role === "worker" && run.state === "evaluating")));
}

export function canRetryMilestone(run, task) {
  if (!["blocked", "interrupted"].includes(task.state)) return false;
  if (run.task_start && !run.tasks?.slice(run.task_start).some(item => item.id === task.id)) return false;
  if (run.state === "stopped" && (run.turns || []).some((t) => t.state === "running")) return false;
  if (["stopped", "blocked", "budget", "working"].includes(run.state)) return true;
  return Boolean(task.conflict) && ["evaluating", "review"].includes(run.state);
}

export function shortSummary(value, limit = 120) {
  const line = String(value || "").split(/\r?\n/).map((s) => s.trim().replace(/^#{1,6}\s+/, "")).find(Boolean) || "";
  const text = plainText(line);
  const sentence = text.match(/^.*?[.!?](?=\s|$)/)?.[0] || text;
  const chars = Array.from(sentence);
  if (chars.length <= limit) return sentence;
  const prefix = chars.slice(0, limit - 1).join("");
  return (prefix.replace(/\s+\S*$/, "") || prefix) + "…";
}

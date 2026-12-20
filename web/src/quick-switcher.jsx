import React, { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, CornerDownLeft, Folder, Inbox, Layers, Plus, Search, Users } from "lucide-react";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Dialog } from "./dialog";
import { runProjectPath, runTitle } from "./run-summary";
import { runStatus, statusLabel } from "./status";
import "./quick-switcher.css";

function SwitcherDialog({ runs, current, views, openPage, close }) {
  const input = useRef(null);
  const list = useId();
  const [query, setQuery] = useState("");
  const [highlight, setHighlight] = useState(null);
  const choices = useMemo(() => {
    const workspace = [
      { id: "new", label: "New run", page: "", icon: Plus },
      { id: "inbox", label: "Needs you", page: "inbox", icon: Inbox },
      { id: "setup", label: "Agent setup", page: "setup", icon: Users },
    ];
    if (runs.length) workspace.unshift({ id: "runs", label: "All runs", page: "runs", icon: Layers });
    const local = current ? views.map(([tab, label, icon]) => ({
      id: "tab-" + tab, label, tab, icon, page: current.id, detail: "This run",
    })) : [];
    const history = runs.map(run => {
      const path = runProjectPath(run);
      const status = statusLabel(runStatus(run));
      return {
        id: "run-" + run.id, label: runTitle(run, { truncate: false }), page: run.id, icon: Folder,
        detail: [path.split("/").filter(Boolean).at(-1), status].filter(Boolean).join(" · "),
        keywords: [path, run.id, status].join(" "),
      };
    });
    return [...workspace, ...local, ...history];
  }, [runs, current, views]);
  const matches = useMemo(() => {
    if (!query.trim()) return choices;
    const terms = query.trim().toLowerCase().split(/\s+/);
    return choices.filter(item => {
      const text = (item.label + " " + (item.keywords || "")).toLowerCase();
      return terms.every(term => text.includes(term));
    });
  }, [choices, query]);
  const index = Math.max(0, matches.findIndex(item => item.id === highlight));
  const active = matches[index];
  const optionId = list + "-" + index;
  useLayoutEffect(() => {
    document.getElementById(optionId)?.scrollIntoView({ block: "nearest" });
  }, [optionId, query]);

  function choose(item) {
    close();
    openPage(item.page, item.tab);
  }
  function keyDown(event) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    }
    if (!active) return;
    if (event.key === "Enter") {
      event.preventDefault();
      choose(active);
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next = index + (event.key === "ArrowDown" ? 1 : -1);
      setHighlight(matches[(next + matches.length) % matches.length].id);
    }
  }

  return <Dialog title="Jump to" className="switcher" initialFocus={input} onClose={close}>
    <div className="switcher-field">
      <Search aria-hidden="true"/>
      <Input ref={input} role="combobox" aria-label="Find a run or view" autoComplete="off"
        aria-controls={list} aria-expanded="true" aria-autocomplete="list"
        aria-activedescendant={active ? optionId : undefined}
        placeholder="Find a run, project or view…" value={query} onKeyDown={keyDown}
        onChange={event => { setQuery(event.target.value); setHighlight(null); }}/>
    </div>
    <div id={list} role="listbox" aria-label="Destinations" className="switcher-results">
      {matches.map(({ id, label, icon: Icon, detail }, i) =>
        <div key={id} role="option" id={list + "-" + i} aria-selected={i === index}
          onMouseDown={e => e.preventDefault()} onClick={() => choose(matches[i])}>
          <Icon aria-hidden="true"/><span>{label}</span>{detail && <small>{detail}</small>}
        </div>)}
    </div>
    {!active && <p role="status">No matches. Try a run name, project or view.</p>}
    <footer><ArrowUp/><ArrowDown/> Navigate <CornerDownLeft/> Open <kbd>Esc</kbd> Close</footer>
  </Dialog>;
}

export function QuickSwitcher({ runs, current, views, openPage }) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    function toggle(event) {
      if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey ||
          event.key.toLowerCase() !== "k" || event.isComposing || event.defaultPrevented) return;
      if (!open && document.querySelector('[role="dialog"][data-state="open"]')) return;
      event.preventDefault();
      if (!event.repeat) setOpen(value => !value);
    }
    const dismiss = () => setOpen(false);
    window.addEventListener("keydown", toggle);
    window.addEventListener("popstate", dismiss);
    return () => {
      window.removeEventListener("keydown", toggle);
      window.removeEventListener("popstate", dismiss);
    };
  }, [open]);

  return <>
    <Button className="jump-trigger" variant="ghost" aria-label="Jump to" aria-keyshortcuts="Meta+k Control+k"
      aria-haspopup="dialog" onClick={() => setOpen(true)}>
      <Search aria-hidden="true"/><span>Jump to…</span><kbd>{/Mac|iPhone|iPad/.test(navigator.platform) ? "⌘ K" : "Ctrl K"}</kbd>
    </Button>
    {open && <SwitcherDialog {...{ runs, current, views, openPage }} close={() => setOpen(false)}/>}
  </>;
}

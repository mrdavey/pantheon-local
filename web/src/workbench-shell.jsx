import React, { useLayoutEffect, useState } from "react";
import { Activity, Box, Cpu, Landmark, Monitor, Moon, Plus, Sun } from "lucide-react";
import { NativeSelect, NativeSelectOption } from "./components/ui/native-select";
import { QuickSwitcher } from "./quick-switcher";
import { Button } from "./components/ui/button";
import { statusLabel } from "./status";

export function WorkbenchHeader({ connected, ready, runs, current, views, openPage, showNew }) {
  const [appearance, setAppearance] = useState(() => localStorage.getItem("pantheon-appearance") || "dark");
  useLayoutEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    function apply() {
      const resolved = appearance === "system" ? (media.matches ? "dark" : "light") : appearance;
      document.documentElement.dataset.appearance = resolved;
      document.documentElement.classList.toggle("dark", resolved === "dark");
    }
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [appearance]);
  const ThemeIcon = { light: Sun, dark: Moon, system: Monitor }[appearance] || Monitor;
  return (
    <header className="workbench-header">
      <div className="brand">
        <span className="brand-emblem"><Landmark aria-hidden="true" /></span>
        <span>Pantheon <span className="brand-local">Local</span></span>
      </div>
      {ready && <QuickSwitcher {...{runs, current, views, openPage}}/>}
      <div className="header-actions">
        {ready && showNew && <Button variant="ghost" aria-label="New run" title="New run" className="header-new" onClick={() => openPage("")}>
          <Plus aria-hidden="true"/><span>New run</span>
        </Button>}
        <span className="local-indicator" data-online={connected}>
          <i />
          {connected ? "Local" : ready ? "Reconnecting" : "Connecting"}
        </span>
        <div className="appearance">
          <ThemeIcon aria-hidden="true" />
          <NativeSelect
            aria-label="Appearance"
            value={appearance}
            onChange={(e) => {
              localStorage.setItem("pantheon-appearance", e.target.value);
              setAppearance(e.target.value);
            }}
          >
            {["dark", "light", "system"].map((v) => (
              <NativeSelectOption key={v} value={v}>
                {v[0].toUpperCase() + v.slice(1)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
      </div>
    </header>
  );
}

export function RunFooter({ run }) {
  return (
    <footer className="run-strip">
      <span>
        <Activity />
        Run {run.id.slice(0, 6)}
        <i /> {statusLabel(run.state)}
      </span>
      <span>
        <Cpu />
        {run.input.workers.length} {run.input.workers.length === 1 ? "worker" : "workers"}
      </span>
      <span>
        <Box />
        Settled tokens {run.tokens?.toLocaleString() ?? "—"}
      </span>
    </footer>
  );
}

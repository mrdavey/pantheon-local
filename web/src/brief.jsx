import { Card } from "./components/ui/card";
import { Loading } from "./status.jsx";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Textarea } from "./components/ui/textarea";
import { NativeSelect } from "./components/ui/native-select";
import { NativeSelectOption } from "./components/ui/native-select";
import { Label } from "./components/ui/label";
import { Checkbox } from "./components/ui/checkbox";
import { ChevronRight, Folder, GitBranch, History, Plus, SlidersHorizontal, Sparkles, Users } from "lucide-react";
import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Dialog } from "./dialog.jsx";
import { availableNames, ModelSettings, ModelSettingsForm, profileLabel, runModel } from "./setup.jsx";

import { addAttachments, AttachmentButton, encodeAttachments, FileList } from "./brief-files.jsx";
import "./brief.css";

import { captureRoute, changeRoute, useRoute } from "./navigation";

import { runProjectPath } from "./run-summary";
import { branchName } from "./review";

const startShortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘ ↵" : "Ctrl ↵";

function defaultWorkers(profiles) {
  if (!profiles.length) return [];
  return Array.from({length:3}, (_, key) => ({key, profile:profiles[key % profiles.length]}));
}

function AddAgent({api, names, profiles, onAdd, onClose}) {
  const [name, setName] = useState(names[0]);
  const selected = names.includes(name) ? name : names[0];
  return <Dialog title="Add agent" onClose={onClose}>
    <Label>Agent profile<NativeSelect value={selected} onChange={event => setName(event.target.value)}>
      {names.map(id => <NativeSelectOption key={id} value={id}>{profileLabel(id, profiles[id])}</NativeSelectOption>)}
    </NativeSelect></Label>
    {selected && <ModelSettingsForm api={api} key={selected} name={selected} profile={profiles[selected]} agentOnly
      submitLabel="Add worker" onClose={onClose} save={({model,effort}) => onAdd({profile:selected,model,effort})} />}
  </Dialog>;
}

export function Brief({ setup, report, checking, checkError, cwd, followup, implementation, api, agentChoice, onSetup, onCreate, perform, busy }) {
  // Keep files and unsent settings in this tab. Switching projects must never
  // transfer a draft (especially its delivery mode) to another implementation.
  const draftKey = followup ? followup.id + "/" + implementation : "new";
  const [drafts, setDrafts] = useState(new Map());
  const draft = drafts.get(draftKey);
  const {
    path = followup ? runProjectPath(followup) : cwd,
    target = branchName(followup?.repo?.Target) || "",
    prompt = "", suggestion = null, original = "", files = [], fileError = "", briefError = "",
    coordinator = setup.coordinator || "", coordinatorModels = {}, workers = null, advisor = "",
    allowChildren = true, unlimited = true, limit = "2", tokens = "", routing = "manual",
    delivery = "auto", destination = "", compare = false, initialFiles = [], importError = "",
  } = draft || {};
  const goal = useRef(null);
  const folder = useRef(null);
  // Reveal the project name without changing the editable path or caret.
  useLayoutEffect(() => {
    const field = folder.current;
    const reveal = () => {
      if (document.activeElement !== field) field.scrollLeft = field.scrollWidth;
    };
    reveal();
    const resize = new ResizeObserver(reveal);
    resize.observe(field);
    field.addEventListener("blur", reveal);
    return () => {
      resize.disconnect();
      field.removeEventListener("blur", reveal);
    };
  }, [path]);
  const route = useRoute();
  const modelName = route.profile;
  const validLimit = !allowChildren || unlimited || (/^[1-9][0-9]*$/.test(limit) && Number(limit) <= 4294967295);
  const tokenError = !/^\d*$/.test(tokens) ? "Enter a whole number of 0 or more." :
    !Number.isSafeInteger(Number(tokens)) ? `Use ${Number.MAX_SAFE_INTEGER.toLocaleString()} or less.` : "";
  const [destinations, setDestinations] = useState(null);
  const [destinationError, setDestinationError] = useState("");
  const [loadingDestinations, setLoadingDestinations] = useState(false);
  const panel = route.page === "new" && (!route.from || followup) ? route.panel : "";
  const setModal = (panel,profile,slot) => changeRoute({panel,profile,slot});
  const [briefNotice, setBriefNotice] = useState("");
  const [picking, setPicking] = useState(false);
  const [dragging, setDragging] = useState(false);
  async function runBriefTask(fn, message) {
    if (briefNotice) return;
    edit({ briefError: "" });
    setBriefNotice(message);
    try { await fn(); }
    catch (error) { edit({ briefError: error.message }); }
    finally { setBriefNotice(""); }
  }
  function addFiles(additions) {
    if (!additions.length) return;
    try { edit({ files: addAttachments(files, additions), fileError: "" }); }
    catch (error) { edit({ fileError: error.message }); }
  }
  async function pickImports() {
    edit({ importError: "" });
    setPicking(true);
    try {
      const selection = await api("/pick-initial-files", { path });
      edit({ initialFiles: [...new Set([...initialFiles, ...selection])] });
    } catch (error) { edit({ importError: error.message }); }
    finally { setPicking(false); }
  }
  useEffect(() => {
    if (agentChoice) {
      edit({ coordinator: agentChoice.name, workers: defaultWorkers([agentChoice.name]) });
    }
  }, [agentChoice]);
  const names = availableNames(report);
  const selectedCoordinator = names.includes(coordinator) ? coordinator : names[0] || "";
  const profile = {...setup.profiles?.[selectedCoordinator],...coordinatorModels[selectedCoordinator]};
  const preferred = (setup.workers || []).filter((name) => names.includes(name));
  const suggestions = preferred.length ? preferred : names;
  const selectedWorkers = (workers ?? defaultWorkers(suggestions)).filter(slot => names.includes(slot.profile));
  const agentCount = selectedWorkers.length + 1;
  function edit(changes) {
    // Starting a different run updates the default team for future briefs.
    const team = names.length ? { coordinator: selectedCoordinator, workers: selectedWorkers } : {};
    setDrafts(current => new Map(current).set(draftKey, { ...team, ...current.get(draftKey), ...changes }));
  }
  function updateWorker(key, values) {
    edit({ workers: selectedWorkers.map(slot => slot.key === key ? {...slot,...values} : slot) });
  }
  const editingSlot = selectedWorkers.find(slot => String(slot.key) === route.slot && slot.profile === modelName);
  const editingCoordinator = route.slot == null && modelName === selectedCoordinator;
  const modal = panel === "model" && !editingSlot && !editingCoordinator ? "team" : panel;
  const advisorName = names.includes(advisor) ? advisor : selectedCoordinator;
  const label = (name) => profileLabel(name, setup.profiles[name]);
  const changePath = next => { if (next !== path) edit({ path: next, initialFiles: [], importError: "" }); };
  async function loadDestinations() {
    setLoadingDestinations(true);
    setDestinationError("");
    try {
      setDestinations(await api("/destinations"));
    } catch (problem) {
      setDestinationError(`Couldn’t load destinations. ${problem.message}`);
    } finally {
      setLoadingDestinations(false);
    }
  }
  const formBusy = busy || Boolean(briefNotice) || picking;
  const shortcutEnabled = suggestion === null && !fileError && !modal && validLimit && !tokenError;
  const ready = shortcutEnabled && !formBusy && report?.git && path.trim() &&
    prompt.trim() && selectedCoordinator && selectedWorkers.length && (delivery !== "deploy" || destination);
  function startFromPrompt(event) {
    if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey ||
        event.defaultPrevented || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    event.preventDefault();
    if (ready && !event.repeat) event.currentTarget.form.requestSubmit();
  }
  function finishSuggestion(accept) {
    edit(accept ? { original: original || prompt, prompt: suggestion, suggestion: null } : { suggestion: null });
    goal.current.focus();
  }
  const create = (event) => {
    event.preventDefault();
    if (!ready) return;
    perform(async () => {
      const stillHere = captureRoute();
      const run = await api("/runs", {
        attachments: await encodeAttachments(files), path, prompt, original_prompt: original, coordinator: selectedCoordinator, coordinator_settings: coordinatorModels[selectedCoordinator], worker_pool: selectedWorkers.map(({key,...worker}) => worker),
        routing: selectedWorkers.length > 1 ? routing : "manual", token_target: Number(tokens),
        subagents: allowChildren, subagent_limit: allowChildren && !unlimited ? Number(limit) : null,
        ...(followup && {followup_of:{run:followup.id, candidate:implementation}}),
        initial_files: initialFiles, target, ...(followup && target ? {base_from_target:true} : {}), compare, delivery, destination: delivery === "deploy" ? destination : "", recipe: { checks: [] },
      });
      // An earlier request can finish after navigation or further edits.
      setDrafts(current => {
        if (current.get(draftKey) !== draft) return current;
        const remaining = new Map(current);
        remaining.delete(draftKey);
        return remaining;
      });
      onCreate(run, stillHere());
    }, "Starting run…");
  };
  return <section className="panel brief">
    <header className="brief-heading">
      <h1 tabIndex={-1}>What should we <em>build<span>?</span></em></h1>
    </header>
    {picking && <Loading top>Choosing files…</Loading>}
    {loadingDestinations && modal !== "advanced" && <Loading top>Loading destinations…</Loading>}
    <form className="new-run-form" onSubmit={create}>
      <Card className={"goal-composer" + (dragging ? " dragging" : "")}
        onDragOver={event => { if (event.dataTransfer.types.includes("Files")) { event.preventDefault(); setDragging(!formBusy); } }}
        onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget)) setDragging(false); }}
        onDrop={event => {
          if (!event.dataTransfer.types.includes("Files")) return;
          event.preventDefault();
          setDragging(false);
          if (!formBusy) addFiles(Array.from(event.dataTransfer.files));
        }}>
        <Textarea ref={goal} id="run-goal" required rows={5} value={prompt} aria-label="Run brief"
          placeholder="Describe the change and how your team should test it…" onChange={event => edit({ prompt: event.target.value })}
          onKeyDown={startFromPrompt} />
        <FileList names={files.map(file => file.name)} disabled={formBusy} remove={i => {
          edit({ files: files.filter((_, index) => i !== index), fileError: "" });
        }} />
        {fileError && <div role="alert" className="notice error"><span>{fileError}</span>
          <Button variant="ghost" type="button" onClick={() => edit({ fileError: "" })}>Dismiss file error</Button></div>}
        {briefError && <p role="alert" className="notice error">{briefError}</p>}
        {briefNotice && <Loading>{briefNotice}</Loading>}
        {suggestion !== null && <div className="brief-suggestion">
          <Label>Suggested brief<Textarea rows={4} value={suggestion} onChange={(event) => edit({ suggestion: event.target.value })} /></Label>
          <div className="suggestion-actions">
            <Button variant="ghost" type="button" onClick={() => finishSuggestion(false)}>Dismiss</Button>
            <Button variant="outline" type="button" disabled={!suggestion.trim()} onClick={() => finishSuggestion(true)}>Use suggestion</Button>
          </div>
        </div>}
        <div className="composer-tools">
          <AttachmentButton add={addFiles} busy={formBusy} />
          <Button variant="ghost" type="button" disabled={formBusy || !!fileError || !prompt.trim() || !advisorName || suggestion !== null}
            onClick={() => runBriefTask(async () => edit({ suggestion: await api("/advice", { profile: advisorName, path, prompt, attachments: await encodeAttachments(files) }) }), "Improving brief…")}>
            <Sparkles aria-hidden="true"/>Improve brief
          </Button>
          {original && <Button variant="ghost" type="button" onClick={() => setModal("original")}><History aria-hidden="true"/>Original brief</Button>}
          <Button variant="default" className="primary start-run" aria-label="Start run" type="submit" disabled={!ready}
            aria-keyshortcuts={shortcutEnabled ? "Meta+Enter Control+Enter" : undefined}>
            Start run{shortcutEnabled && <kbd aria-hidden="true">{startShortcut}</kbd>}
          </Button>
        </div>
      </Card>
      <div className="run-preferences">
        <div className="project-picker">
          <Label htmlFor="project-folder"><Folder aria-hidden="true"/>Project folder</Label>
          <div className="path-controls">
            <Input ref={folder} id="project-folder" required value={path} title={path} spellCheck={false} autoCapitalize="none" onChange={(event) => changePath(event.target.value)} placeholder="/path/to/project" />
            <Button variant="outline" type="button" disabled={formBusy} onClick={() => runBriefTask(async () => {
              const folder = await api("/project-folder", {});
              if (folder) changePath(folder);
            }, "Choosing a folder…")}>Browse…</Button>
          </div>
        </div>
        {followup && <div className="project-picker">
          <Label htmlFor="target-branch"><GitBranch aria-hidden="true"/>Target branch</Label>
          <Input id="target-branch" value={target} onChange={event => edit({ target: event.target.value })} placeholder="Current branch" />
        </div>}
        {names.length ? <Button variant="ghost" type="button" className="team-control" onClick={() => setModal("team")}
          aria-label="Team" aria-describedby="team-summary" aria-haspopup="dialog">
          <Users aria-hidden="true"/>Team
          <span id="team-summary">{agentCount} {agentCount === 1 ? "agent" : "agents"} · {label(selectedCoordinator)} coordinates</span>
          <ChevronRight aria-hidden="true"/>
        </Button> : checking ? <Loading>Checking local agents…</Loading> : <p>{checkError || "Set up an agent to start your first run."} <Button variant="outline" type="button" onClick={onSetup}>Agent setup</Button></p>}
        <Button variant="ghost" type="button" className="team-control" onClick={() => setModal("advanced")}
          aria-label="Advanced settings" aria-describedby="delivery-summary" aria-haspopup="dialog">
          <SlidersHorizontal aria-hidden="true"/>Advanced settings
          <span id="delivery-summary">{delivery === "auto" ? "Merge after checks pass" : delivery === "review" ? "Review before landing" :
            destination ? "Merge and deploy to " + destination : "Choose a deployment destination"}</span>
          <ChevronRight aria-hidden="true"/>
        </Button>
      </div>
      {!!names.length && !selectedWorkers.length && <p>Open Team and add a worker to start this run.</p>}
      {!validLimit && modal !== "team" && <p role="alert">In Team, set the subagent limit to at least 1.</p>}
      {tokenError && modal !== "advanced" && <p role="alert">Correct the token target in Advanced settings.</p>}
      {report && !report.git && <p role="alert">Git is required. <Button variant="outline" type="button" onClick={onSetup}>Agent setup</Button></p>}
    </form>
    {(["team","model","add-agent"].includes(modal)) && <Dialog title="Team" onClose={() => { if (modal === "team") setModal(""); }}>
      <div className="roles">
        <div><Label>Coordinator<NativeSelect aria-label="Coordinator" required title={label(selectedCoordinator)} value={selectedCoordinator} onChange={(event) => edit({ coordinator: event.target.value })}>
          {names.map((name) => <NativeSelectOption key={name} value={name}>{label(name)}</NativeSelectOption>)}</NativeSelect></Label>
          <Button variant="outline" type="button" className="model-link text-button" onClick={() => { setModal("model",selectedCoordinator); }}>
            {[profile?.model || profile?.detected?.label || "Agent default", profile?.effort || profile?.detected?.effort].filter(Boolean).join(" · ")} · Model settings
          </Button>
        </div>
        <fieldset className="worker-pool"><legend>Workers</legend>
          <Button type="button" className="add-worker" onClick={() => setModal("add-agent")}><Plus aria-hidden="true"/>Add agent</Button>
          <ol tabIndex={0} aria-label="Workers in this run">{selectedWorkers.map((slot,index) => {
            const {model,effort} = runModel({...setup.profiles[slot.profile],...slot});
            return <li key={slot.key}><div className="worker-pool-heading"><div><strong>{index+1}. {label(slot.profile)}</strong>
              <small>{model} · {effort}</small></div><div className="actions">
              <Button variant="outline" aria-label={`Settings for worker ${index+1}`} onClick={() => setModal("model",slot.profile,String(slot.key))}>Settings</Button>
              <Button variant="ghost" aria-label={`Remove worker ${index+1}`} onClick={() => edit({ workers: selectedWorkers.filter(w => w.key !== slot.key) })}>Remove</Button></div></div>
            </li>;
          })}</ol>
          {!selectedWorkers.length && <p>Add a worker to start this run.</p>}
        </fieldset>
      </div>
      <fieldset className="subagent-settings"><legend>Delegation</legend>
        <Label className="checkbox"><Checkbox checked={allowChildren} onCheckedChange={allowChildren => edit({ allowChildren })} />Allow subagents</Label>
        {allowChildren && <><Label className="checkbox"><Checkbox checked={unlimited} onCheckedChange={unlimited => edit({ unlimited })} />Unlimited subagents</Label>
          {!unlimited && <Label>Concurrent subagents<Input type="number" min="1" max="4294967295" value={limit} aria-invalid={!validLimit} onChange={e => edit({ limit: e.target.value })} /></Label>}
          {!validLimit && <p role="alert">Enter a whole number of 1 or more.</p>}</>}
      </fieldset>
      <div className="dialog-footer"><Button variant="outline" type="button" disabled={!validLimit || !selectedWorkers.length} onClick={() => setModal("")}>Done</Button></div>
      {modal === "add-agent" && <AddAgent api={api} names={names} profiles={setup.profiles} onClose={() => setModal("team")}
        onAdd={slot => edit({ workers: [...selectedWorkers,{...slot,key:crypto.randomUUID()}] })}/>}
      {modal === "model" && <ModelSettings api={api} key={editingSlot?.key ?? "coordinator"} name={modelName}
        runLabel={editingSlot ? `worker ${selectedWorkers.indexOf(editingSlot)+1} · ${label(modelName)}` : `coordinator · ${label(modelName)}`}
        profile={editingSlot ? {...setup.profiles[modelName],...editingSlot} : profile}
        save={({model,effort}) => editingSlot ? updateWorker(editingSlot.key,{model,effort}) :
          edit({ coordinatorModels: {...coordinatorModels,[modelName]:{model,effort}} })}
        onClose={() => setModal("team")} />}
    </Dialog>}
    {modal === "advanced" && <Dialog className="advanced-sheet" title="Advanced settings" onClose={() => { if (!picking) setModal(""); }}>
      <div className="options brief-options">
        <Label>Delivery<NativeSelect value={delivery} onChange={(event) => {
          edit({ delivery: event.target.value });
          if (event.target.value === "deploy" && destinations === null && !loadingDestinations) loadDestinations();
        }}><NativeSelectOption value="auto">Auto-land</NativeSelectOption><NativeSelectOption value="review">Review before landing</NativeSelectOption><NativeSelectOption value="deploy">Auto-land and deploy</NativeSelectOption></NativeSelect></Label>
        <Label>Worker routing<NativeSelect value={routing} disabled={selectedWorkers.length < 2} onChange={(event) => edit({ routing: event.target.value })}>
          <NativeSelectOption value="manual">Let the coordinator choose</NativeSelectOption><NativeSelectOption value="balanced">Balance score and cost</NativeSelectOption>
          <NativeSelectOption value="quality">Highest benchmark score</NativeSelectOption><NativeSelectOption value="economy">Favor lower cost</NativeSelectOption>
        </NativeSelect></Label>
        {delivery === "deploy" && <div className="destination-field">
          <Label>Destination<NativeSelect value={destination} disabled={loadingDestinations} onChange={(event) => edit({ destination: event.target.value })}>
            <NativeSelectOption value="">Choose a deployment destination</NativeSelectOption>{destinations?.map((name) => <NativeSelectOption key={name}>{name}</NativeSelectOption>)}</NativeSelect></Label>
          {loadingDestinations ? <Loading>Loading destinations…</Loading> : destinationError || !destinations?.length ?
            <><p role={destinationError ? "alert" : undefined}>{destinationError || <>Add a deployment destination to <code>destinations.json</code>, then reload the list.</>}</p>
              <Button variant="outline" type="button" onClick={loadDestinations}>Reload destinations</Button></> :
            <p>After checks pass, Pantheon can merge the commit and deploy it here automatically.</p>}
        </div>}
        <Label>Advisor<NativeSelect aria-label="Advisor" value={names.includes(advisor) ? advisor : ""} onChange={(event) => edit({ advisor: event.target.value })}><NativeSelectOption value="">Use coordinator</NativeSelectOption>{names.map((name) => <NativeSelectOption key={name} value={name}>{label(name)}</NativeSelectOption>)}</NativeSelect></Label>
        <div><Label>Token target<Input inputMode="numeric" value={tokens} placeholder="Optional"
          aria-invalid={!!tokenError} aria-describedby={tokenError ? "token-target-error" : undefined}
          onChange={event => edit({ tokens: event.target.value })} /></Label>
          {tokenError && <p id="token-target-error" role="alert">{tokenError}</p>}
        </div>
        {!followup && <Label>Target branch<Input value={target} onChange={(event) => edit({ target: event.target.value })} placeholder="Current branch" /></Label>}
        <div className="file-field"><span>Files to import at the start</span>
          <Button variant="outline" type="button" disabled={!path.trim() || picking} onClick={pickImports}>{picking ? "Choosing files…" : initialFiles.length ? "Add more files…" : "Choose files…"}</Button>
          <FileList names={initialFiles} disabled={picking} remove={i => edit({ initialFiles: initialFiles.filter((_, index) => i !== index) })} />
          {importError && <p role="alert" className="notice error">{importError}</p>}
        </div>
        <Label className="checkbox"><Checkbox checked={compare} onCheckedChange={compare => edit({ compare })} />Compare approaches against a baseline</Label>
      </div>
      <div className="dialog-footer"><Button variant="default" className="primary" disabled={picking || !!tokenError} onClick={() => setModal("")}>Done</Button></div>
    </Dialog>}
    {modal === "original" && original && <Dialog title="Original brief" onClose={() => setModal("")}>
      <p className="original-brief">{original}</p><Button variant="outline" onClick={() => { edit({ prompt: original, original: "" }); setModal(""); }}>Restore original</Button>
    </Dialog>}
  </section>;
}

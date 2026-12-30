import React, { useId, useLayoutEffect, useRef, useState } from "react";
import { captureRoute } from "./navigation";
import { Dialog as Root, DialogContent, DialogTitle } from "./components/ui/dialog";
import { Button } from "./components/ui/button";
import { MessageCircleQuestion, X } from "lucide-react";
import "./dialog.css";

// Scope a confirmation to the current view. Back and Forward never replay it.
export function ConfirmAction({ title, trigger, action, submit, children, ...button }) {
  const [review, setReview] = useState(null);
  const [error, setError] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const cancel = useRef(null);
  const descriptionId = useId();
  const close = () => { setReview(null); setError(""); };
  // Closing a submitted review cannot recall the command. Keep its result at
  // the original control, including when that control is inside another dialog.
  const alert = error && <p className="notice error" role="alert">{error}</p>;
  return <>
    <Button {...button} type="button" aria-haspopup="dialog" disabled={button.disabled && !submitting}
      aria-disabled={submitting || undefined} onClick={() => {
      if (submitting) return;
      setError("");
      setReview({active:captureRoute()});
    }}>{trigger}</Button>
    {review?.active() ? <Dialog title={title} initialFocus={cancel} descriptionId={descriptionId} onClose={close}>
      <div id={descriptionId}>{children}</div>
      {alert}
      <div className="dialog-footer">
        <Button ref={cancel} variant="outline" onClick={close}>{submitting ? "Close" : "Cancel"}</Button>
        <Button disabled={button.disabled || submitting} onClick={async () => {
          setError("");
          setSubmitting(true);
          if (await submit(setError)) setReview(null);
          setSubmitting(false);
        }}>{action}</Button>
      </div>
    </Dialog> : alert}
  </>;
}

export function Dialog({ title, onClose, children, className = "", placement = "center", pageKey, titleAction, onExplain, initialFocus, descriptionId }) {
  const opener = useRef(document.activeElement);
  const content = useRef(null);
  const previousPage = useRef(pageKey);
  const heading = useRef(null);
  useLayoutEffect(() => {
    if (previousPage.current !== pageKey) heading.current?.focus();
    previousPage.current = pageKey;
  }, [pageKey]);
  // A child dialog can receive Escape before Radix has registered its dismiss layer.
  useLayoutEffect(() => {
    function escape(event) {
      if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
      if (event.target.matches?.('input[role="combobox"][aria-expanded="true"]')) return;
      const dialogs = document.querySelectorAll('[data-slot="dialog-content"][data-state="open"]');
      if (dialogs[dialogs.length - 1] !== content.current) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) onClose();
    }
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  }, [onClose]);
  return <Root open onOpenChange={open => { if (!open) onClose(); }}>
    <DialogContent placement={placement} ref={content} aria-describedby={descriptionId} className={`workbench-dialog ${className}`}
      onOpenAutoFocus={event => {
        if (!initialFocus?.current) return;
        event.preventDefault();
        // Don't scroll a long confirmation past the destination and commit.
        const belowFold = initialFocus.current.getBoundingClientRect().bottom > content.current.getBoundingClientRect().bottom;
        (belowFold ? heading : initialFocus).current.focus();
      }}
      onEscapeKeyDown={event => {
        if (event.target.matches?.('input[role="combobox"][aria-expanded="true"]')) event.preventDefault();
      }}
      onCloseAutoFocus={event => {
        event.preventDefault();
        // Radix restores focus asynchronously. Keep a newer user-selected field active.
        const focused = document.activeElement;
        if (opener.current?.isConnected && (!focused || focused === document.body || focused === opener.current)) {
          opener.current.focus({ preventScroll: true });
        }
      }}>
      <header className="dialog-heading"><DialogTitle ref={heading} tabIndex={-1}>{title}</DialogTitle>{titleAction}
        <div className="dialog-actions">{onExplain && <Button variant="ghost" size="sm" onClick={() => {onClose(); onExplain();}}><MessageCircleQuestion aria-hidden="true"/>Explain this</Button>}
        <Button variant="ghost" size="icon" type="button" aria-label="Close dialog" onClick={onClose}><X /></Button></div>
      </header>
      {children}
    </DialogContent>
  </Root>;
}

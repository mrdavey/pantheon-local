import React from "react";
import { changeRoute } from "./navigation";

function routeHref(values) {
  return "?" + new URLSearchParams(Object.entries(values).filter(([, value]) => value != null && value !== ""));
}

export function RouteLink({ values, reset = false, replace = false, onNavigate, children, ...props }) {
  const state = reset ? {} : Object.fromEntries(new URLSearchParams(location.search));
  return <a {...props} href={routeHref({ ...state, ...values })} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    event.preventDefault();
    onNavigate?.(event.currentTarget);
    changeRoute(values, { reset, replace });
  }}>{children}</a>;
}

import React from "react";
import { ChevronRight } from "lucide-react";
import { Button } from "./components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "./components/ui/collapsible";

export function DisclosureTrigger({ children, ...props }) {
  return (
    <CollapsibleTrigger asChild>
      <Button type="button" variant="ghost" className="disclosure-trigger" {...props}>
        <ChevronRight aria-hidden="true" />
        {children}
      </Button>
    </CollapsibleTrigger>
  );
}

export function Disclosure({ title, children, ...props }) {
  return (
    <Collapsible {...props}>
      <DisclosureTrigger>{title}</DisclosureTrigger>
      <CollapsibleContent>{children}</CollapsibleContent>
    </Collapsible>
  );
}

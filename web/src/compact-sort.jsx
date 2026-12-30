import React from "react";
import { ArrowDown, ArrowUp } from "lucide-react";
import { Button } from "./components/ui/button";
import { NativeSelect, NativeSelectOption } from "./components/ui/native-select";

// Narrow tables use the same sort keys and direction as their column headers.
export function CompactSort({ label, headings, column, descending, sortBy }) {
  return <div className="compact-sort">
    <span>Sort by</span>
    <NativeSelect aria-label={label} value={column} onChange={event => sortBy(event.target.value)}>
      {Object.entries(headings).map(([key, name]) =>
        <NativeSelectOption key={key} value={key}>{name}</NativeSelectOption>)}
    </NativeSelect>
    <Button variant="ghost" aria-label={descending ? "Sort ascending" : "Sort descending"}
      onClick={() => sortBy(column)}>
      {descending ? <ArrowDown/> : <ArrowUp/>}
    </Button>
  </div>;
}

export type ExpandedResults = Record<string, string>;
export type OverflowingResults = Record<string, string>;

export function toggleEngineResultExpanded(
  previous: ExpandedResults,
  engineId: string,
  text: string,
): ExpandedResults {
  if (previous[engineId] === text) {
    const next = { ...previous };
    delete next[engineId];
    return next;
  }
  return { ...previous, [engineId]: text };
}

export function toggleAllLongResultsExpanded(
  previous: ExpandedResults,
  longEngineIds: ReadonlyArray<string>,
  overflowingResults: OverflowingResults,
  expand: boolean,
): ExpandedResults {
  const next = { ...previous };
  for (const engineId of longEngineIds) {
    if (expand) {
      const text = overflowingResults[engineId];
      if (text !== undefined) {
        next[engineId] = text;
      }
    } else {
      delete next[engineId];
    }
  }
  return next;
}

export function areAllLongResultsExpanded(
  longEngineIds: ReadonlyArray<string>,
  expandedResults: ExpandedResults,
  overflowingResults: OverflowingResults,
): boolean {
  return (
    longEngineIds.length > 0 &&
    longEngineIds.every(
      (engineId) => expandedResults[engineId] === overflowingResults[engineId],
    )
  );
}

export function findLongResultEngines(
  items: ReadonlyArray<{
    engine: string;
    status: string;
    text?: string | null;
  }>,
  overflowingResults: OverflowingResults,
): string[] {
  return items
    .filter(
      (item) =>
        item.status === "ok" &&
        Boolean(item.text) &&
        overflowingResults[item.engine] === item.text,
    )
    .map((item) => item.engine);
}

export function shouldCollapseText(
  scrollHeight: number,
  maxHeight: number,
): boolean {
  return scrollHeight > maxHeight;
}

export type SourceView = "hidden" | "source" | "empty";

export function resolveSourceView(
  inputMode: boolean,
  sourceText: string | undefined,
): SourceView {
  if (inputMode) {
    return "hidden";
  }
  return sourceText ? "source" : "empty";
}

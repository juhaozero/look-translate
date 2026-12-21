import { describe, expect, it } from "vitest";
import {
  areAllLongResultsExpanded,
  findLongResultEngines,
  resolveSourceView,
  shouldCollapseText,
  toggleAllLongResultsExpanded,
  toggleEngineResultExpanded,
} from "./popupState";

describe("popup collapse state", () => {
  it("toggles one engine result expanded state and collapses when toggled again", () => {
    const expanded = toggleEngineResultExpanded({}, "google_web", "long text");
    expect(expanded).toEqual({ google_web: "long text" });
    expect(toggleEngineResultExpanded(expanded, "google_web", "long text")).toEqual({});
    // A new result text should not inherit the old expanded state.
    expect(toggleEngineResultExpanded(expanded, "google_web", "new text")).toEqual({
      google_web: "new text",
    });
  });

  it("only reports overflowing ok results as long engines", () => {
    const items = [
      { engine: "google_web", status: "ok", text: "long" },
      { engine: "baidu", status: "loading", text: "long" },
      { engine: "deepl", status: "error", text: "long" },
      { engine: "youdao", status: "ok", text: "short" },
    ];
    expect(
      findLongResultEngines(items, {
        google_web: "long",
        baidu: "long",
        deepl: "long",
        youdao: "other",
      }),
    ).toEqual(["google_web"]);
  });

  it("expands and collapses all long results together", () => {
    const overflowing = { google_web: "long-a", baidu: "long-b" };
    const ids = ["google_web", "baidu"];
    expect(areAllLongResultsExpanded(ids, {}, overflowing)).toBe(false);

    const allExpanded = toggleAllLongResultsExpanded({}, ids, overflowing, true);
    expect(allExpanded).toEqual(overflowing);
    expect(areAllLongResultsExpanded(ids, allExpanded, overflowing)).toBe(true);

    const allCollapsed = toggleAllLongResultsExpanded(
      allExpanded,
      ids,
      overflowing,
      false,
    );
    expect(allCollapsed).toEqual({});
    expect(areAllLongResultsExpanded([], allCollapsed, overflowing)).toBe(false);
  });

  it("uses a strict scroll-height threshold", () => {
    expect(shouldCollapseText(112, 112)).toBe(false);
    expect(shouldCollapseText(113, 112)).toBe(true);
  });
});

describe("popup source visibility", () => {
  it("hides the source block in input mode", () => {
    expect(resolveSourceView(true, "hello")).toBe("hidden");
    expect(resolveSourceView(false, "hello")).toBe("source");
    expect(resolveSourceView(false, undefined)).toBe("empty");
    expect(resolveSourceView(false, "")).toBe("empty");
  });
});

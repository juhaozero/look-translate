import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppConfig,
  CapturePayload,
  EngineTranslationResult,
  TranslationPayload,
} from "../shared/types";
import { TARGET_LANGS, normalizeLangCode, resolveEngineLabel } from "../shared/options";
import { EngineIcon } from "../shared/EngineIcon";
import {
  areAllLongResultsExpanded,
  findLongResultEngines,
  resolveSourceView,
  shouldCollapseText,
  toggleAllLongResultsExpanded,
  toggleEngineResultExpanded,
} from "./popupState";
import "./popup.css";

const DEFAULT_COLLAPSED_RESULT_MAX_HEIGHT = 112;

function collapsedResultMaxHeight(): number {
  if (typeof window === "undefined") {
    return DEFAULT_COLLAPSED_RESULT_MAX_HEIGHT;
  }
  const raw = window
    .getComputedStyle(document.documentElement)
    .getPropertyValue("--popup-collapse-height");
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed > 0
    ? parsed
    : DEFAULT_COLLAPSED_RESULT_MAX_HEIGHT;
}

function useOverflowingText(text: string) {
  const [element, setElement] = useState<HTMLParagraphElement | null>(null);
  const [overflowing, setOverflowing] = useState(false);
  const textRef = useCallback((node: HTMLParagraphElement | null) => {
    setElement(node);
  }, []);

  useLayoutEffect(() => {
    if (!element) {
      setOverflowing(false);
      return;
    }
    const measure = () => {
      setOverflowing(
        shouldCollapseText(element.scrollHeight, collapsedResultMaxHeight()),
      );
    };
    measure();
    const observer =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(measure)
        : null;
    observer?.observe(element);
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [element, text]);

  return { textRef, overflowing };
}

type EngineResultCardProps = {
  item: EngineTranslationResult;
  copied: boolean;
  copyFailed: boolean;
  expanded: boolean;
  onToggleExpand: () => void;
  onCopy: () => void;
  onOverflowChange: (overflowing: boolean) => void;
};

function EngineResultCard({
  item,
  copied,
  copyFailed,
  expanded,
  onToggleExpand,
  onCopy,
  onOverflowChange,
}: EngineResultCardProps) {
  const text = item.text ?? "";
  const isOk = item.status === "ok" && Boolean(item.text);
  const { textRef, overflowing } = useOverflowingText(text);
  const contentId = useId();
  const onOverflowChangeRef = useRef(onOverflowChange);
  onOverflowChangeRef.current = onOverflowChange;

  useLayoutEffect(() => {
    onOverflowChangeRef.current(overflowing);
  }, [overflowing, text]);

  const collapsed = overflowing && !expanded;

  return (
    <section
      className={
        item.status === "error"
          ? "popup-block popup-result is-error"
          : item.status === "loading"
            ? "popup-block popup-result is-loading"
            : "popup-block popup-result"
      }
      aria-busy={item.status === "loading" ? true : undefined}
    >
      <div
        className={
          overflowing
            ? "popup-block-head is-collapsible"
            : "popup-block-head"
        }
        onClick={overflowing ? onToggleExpand : undefined}
        title={overflowing ? (expanded ? "收起译文" : "展开译文") : undefined}
      >
        <h2 className="popup-engine-name">
          <EngineIcon engine={item.engine} size="sm" />
          <span>{resolveEngineLabel(item.engine)}</span>
        </h2>
        <div className="popup-meta">
          {item.detectedSourceLang ? (
            <span className="popup-chip">检测 {item.detectedSourceLang}</span>
          ) : null}
          {item.cached ? <span className="popup-chip is-soft">缓存</span> : null}
          {item.status === "loading" ? (
            <span className="popup-chip is-loading">
              <span className="popup-spinner" aria-hidden="true" />
              翻译中
            </span>
          ) : null}
          {item.status === "error" ? (
            <span className="popup-chip is-error">失败</span>
          ) : null}
          {isOk && collapsed ? (
            <span className="popup-chip is-soft">
              {text.length} 字 · {text.split(/\r?\n/).length} 行
            </span>
          ) : null}
          {isOk && overflowing ? (
            <button
              type="button"
              className={
                expanded
                  ? "popup-btn popup-btn-toggle is-expanded"
                  : "popup-btn popup-btn-toggle"
              }
              aria-expanded={expanded}
              aria-controls={contentId}
              title={expanded ? "收起译文" : "展开译文"}
              onClick={(event) => {
                event.stopPropagation();
                onToggleExpand();
              }}
            >
              {expanded ? "收起" : "展开"}
            </button>
          ) : null}
          {isOk ? (
            <button
              type="button"
              className="popup-btn popup-btn-copy"
              aria-label={`复制 ${resolveEngineLabel(item.engine)} 译文`}
              onClick={(event) => {
                event.stopPropagation();
                onCopy();
              }}
            >
              {copied ? "已复制" : copyFailed ? "复制失败" : "复制"}
            </button>
          ) : null}
        </div>
      </div>
      {isOk ? (
        <p
          ref={textRef}
          id={contentId}
          className={
            collapsed
              ? "popup-result-text is-collapsed"
              : "popup-result-text"
          }
        >
          {text}
        </p>
      ) : item.status === "loading" ? (
        <div className="popup-skeleton-lines" aria-label="翻译中">
          <span />
          <span />
          <span />
        </div>
      ) : (
        <p className="popup-result-error">
          {item.error || "翻译失败"}
        </p>
      )}
    </section>
  );
}

export function PopupApp() {
  const [capture, setCapture] = useState<CapturePayload | null>(null);
  const [translation, setTranslation] = useState<TranslationPayload | null>(
    null,
  );
  const [targetLang, setTargetLang] = useState("zh-CN");
  const [inputMode, setInputMode] = useState(false);
  const [draft, setDraft] = useState("");
  const [inputTarget, setInputTarget] = useState("auto");
  const [submitting, setSubmitting] = useState(false);
  const [requestError, setRequestError] = useState<string | null>(null);
  const [isComposing, setIsComposing] = useState(false);
  const autoTranslateTimerRef = useRef<number | null>(null);
  const inputModeRef = useRef(false);
  const sessionRef = useRef(0);
  const expectedTextRef = useRef<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [copiedEngine, setCopiedEngine] = useState<string | null>(null);
  const [expandedResults, setExpandedResults] = useState<Record<string, string>>({});
  const [overflowingResults, setOverflowingResults] = useState<Record<string, string>>({});
  const [expandedSourceText, setExpandedSourceText] = useState<string | null>(null);
  const [expandedDictionaryText, setExpandedDictionaryText] = useState<string | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const copyTimerRef = useRef<number | null>(null);
  const dictionaryText = translation?.dictionaryText ?? "";
  const dictionaryExpanded = expandedDictionaryText === dictionaryText;
  const { textRef: dictionaryTextRef, overflowing: dictionaryOverflowing } =
    useOverflowingText(dictionaryText);

  useEffect(() => {
    invoke<AppConfig>("get_config")
      .then((config) => {
        if (config.general?.target_lang) {
          setTargetLang(normalizeLangCode(config.general.target_lang) || "zh-CN");
        }
      })
      .catch(console.error);

    invoke<CapturePayload | null>("get_last_capture")
      .then((payload) => {
        if (payload && !inputModeRef.current) {
          setCapture(payload);
        }
      })
      .catch(console.error);

    invoke<TranslationPayload | null>("get_last_translation")
      .then((payload) => {
        if (payload && !inputModeRef.current) {
          setTranslation(payload);
          if (payload.targetLang) {
            setTargetLang(payload.targetLang);
          }
        }
      })
      .catch(console.error);

    const unlisteners: Array<() => void> = [];
    let disposed = false;
    const keepListener = (fn: () => void) => {
      if (disposed) fn();
      else unlisteners.push(fn);
    };
    const openInput = () => {
      sessionRef.current += 1;
      inputModeRef.current = true;
      expectedTextRef.current = null;
      setInputMode(true);
      setDraft("");
      setIsComposing(false);
      setInputTarget("auto");
      setCapture(null);
      setTranslation(null);
      setRequestError(null);
      setCopiedEngine(null);
      setSubmitting(false);
      window.requestAnimationFrame(() => inputRef.current?.focus());
    };
    listen("input-translation-opened", openInput)
      .then(keepListener).catch(console.error);
    invoke<boolean>("get_popup_input_mode").then((mode) => {
      if (!disposed && mode) openInput();
    }).catch(console.error);

    listen<CapturePayload>("capture-updated", (event) => {
      sessionRef.current += 1;
      inputModeRef.current = false;
      expectedTextRef.current = null;
      setInputMode(false);
      setSubmitting(false);
      setRequestError(null);
      setCapture(event.payload);
      setTranslation(null);
      setCopiedEngine(null);
    })
      .then(keepListener)
      .catch(console.error);

    listen<TranslationPayload>("translation-updated", (event) => {
      if (inputModeRef.current && event.payload.sourceText !== expectedTextRef.current) return;
      setTranslation(event.payload);
      if (event.payload.targetLang) {
        setTargetLang(event.payload.targetLang);
      }
    })
      .then(keepListener)
      .catch(console.error);

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      if (autoTranslateTimerRef.current !== null) {
        window.clearTimeout(autoTranslateTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        void invoke("hide_popup_window");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const captureFailed = Boolean(capture?.error);
  const sourceText = captureFailed
    ? undefined
    : capture && !capture.empty
      ? capture.text
      : translation?.sourceText;
  const sourceExpanded = expandedSourceText === sourceText;
  const { textRef: sourceTextRef, overflowing: sourceOverflowing } =
    useOverflowingText(sourceText ?? "");
  const canTranslate = inputMode || Boolean(sourceText && sourceText.trim());
  const engineResults = translation?.results ?? [];
  const isOcr = capture?.source === "ocr";
  const isLoading =
    submitting ||
    (!captureFailed &&
      (translation?.status === "loading" ||
        engineResults.some((item) => item.status === "loading")));
  const showEngineResults = !captureFailed && engineResults.length > 0;
  const sourceView = resolveSourceView(inputMode, sourceText);
  const longResultEngines = findLongResultEngines(
    engineResults,
    overflowingResults,
  );
  const allLongResultsExpanded = areAllLongResultsExpanded(
    longResultEngines,
    expandedResults,
    overflowingResults,
  );

  // Keep the original text and first result in view while engines finish.
  useEffect(() => {
    bodyRef.current?.scrollTo({ top: 0, behavior: "instant" });
  }, [sourceText, inputMode]);

  const runTranslate = useCallback(async (nextTarget: string, text?: string) => {
    if (!text?.trim()) {
      return;
    }
    if (autoTranslateTimerRef.current !== null) {
      window.clearTimeout(autoTranslateTimerRef.current);
      autoTranslateTimerRef.current = null;
    }
    setCopiedEngine(null);
    setRequestError(null);
    setSubmitting(true);
    const session = ++sessionRef.current;
    expectedTextRef.current = text;
    try {
      await invoke<TranslationPayload>("translate_text", {
        text,
        targetLang: nextTarget === "auto" ? null : nextTarget,
      });
    } catch (error) {
      if (session === sessionRef.current) setRequestError(String(error));
    } finally {
      if (session === sessionRef.current) setSubmitting(false);
    }
  }, []);

  useEffect(() => {
    if (!inputMode || isComposing || !draft.trim()) return;
    autoTranslateTimerRef.current = window.setTimeout(() => {
      autoTranslateTimerRef.current = null;
      void runTranslate(inputTarget, draft.trim());
    }, 500);
    return () => {
      if (autoTranslateTimerRef.current !== null) {
        window.clearTimeout(autoTranslateTimerRef.current);
        autoTranslateTimerRef.current = null;
      }
    };
  }, [inputMode, draft, inputTarget, isComposing, runTranslate]);

  function invalidateInputTranslation() {
    sessionRef.current += 1;
    expectedTextRef.current = null;
    setTranslation(null);
    setRequestError(null);
    setSubmitting(false);
    setCopiedEngine(null);
  }

  async function onTargetLangChange(next: string) {
    if (inputMode) {
      invalidateInputTranslation();
      setInputTarget(next);
      return;
    }
    setTargetLang(next);
    await runTranslate(next, sourceText);
  }

  function toggleEngineResult(engineId: string, text: string) {
    setExpandedResults((previous) =>
      toggleEngineResultExpanded(previous, engineId, text),
    );
  }

  function toggleAllLongResults(expand: boolean) {
    setExpandedResults((previous) =>
      toggleAllLongResultsExpanded(
        previous,
        longResultEngines,
        overflowingResults,
        expand,
      ),
    );
  }

  const handleResultOverflow = useCallback(
    (engineId: string, text: string, overflowing: boolean) => {
      setOverflowingResults((previous) => {
        if (!overflowing) {
          if (!(engineId in previous)) return previous;
          const next = { ...previous };
          delete next[engineId];
          return next;
        }
        if (previous[engineId] === text) return previous;
        return { ...previous, [engineId]: text };
      });
    },
    [],
  );

  async function copyEngineText(engineId: string, text: string) {
    if (!text.trim()) {
      return;
    }
    try {
      await invoke("copy_text", { text });
      setCopiedEngine(engineId);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedEngine(null);
        copyTimerRef.current = null;
      }, 1500);
    } catch (error) {
      console.error(error);
      setCopiedEngine(`error:${engineId}`);
    }
  }

  async function clearCache() {
    setCopiedEngine(null);
    try {
      await invoke("clear_translation_cache");
      const text = inputMode ? draft.trim() : sourceText;
      if (text?.trim()) {
        await runTranslate(inputMode ? inputTarget : targetLang, text);
      }
    } catch (error) {
      console.error(error);
    }
  }

  return (
    <main className="popup-shell">
      <div className="popup-accent" aria-hidden="true" />

      <header className="popup-header">
        <h1 className={isOcr ? "popup-title is-ocr" : "popup-title"}>
          {inputMode ? "输入翻译" : isOcr ? "OCR 翻译" : "划词翻译"}
        </h1>
        <button
          type="button"
          className="popup-icon-btn"
          title="关闭 (Esc)"
          aria-label="关闭"
          onClick={() => void invoke("hide_popup_window")}
        >
          <IconClose />
        </button>
      </header>

      <div className="popup-toolbar">
        <label className="popup-lang">
          <span className="popup-lang-head">
            <span>目标语</span>
            {inputMode && inputTarget === "auto" ? (
              <span className="popup-lang-hint">
                自动：中英互译，其他语言用默认目标
              </span>
            ) : null}
          </span>
          <select
            value={inputMode ? inputTarget : targetLang}
            disabled={!canTranslate || (!inputMode && isLoading)}
            onChange={(event) => void onTargetLangChange(event.target.value)}
          >
            {inputMode ? <option value="auto">自动互译</option> : null}
            {TARGET_LANGS.map((lang) => (
              <option key={lang.value} value={lang.value}>
                {lang.label}
              </option>
            ))}
            {!TARGET_LANGS.some((lang) => lang.value === targetLang) ? (
              <option value={targetLang}>{targetLang}</option>
            ) : null}
          </select>
        </label>
        <button
          type="button"
          className="popup-btn"
          title="清空翻译缓存并重新翻译"
          disabled={isLoading}
          onClick={() => void clearCache()}
        >
          清空缓存
        </button>
      </div>

      <div className="popup-body" ref={bodyRef}>
        {inputMode ? (
          <form className="popup-input-form" onSubmit={(event) => {
            event.preventDefault();
            void runTranslate(inputTarget, draft.trim());
          }}>
            <label htmlFor="translation-input">要翻译的文本</label>
            <textarea
              id="translation-input"
              ref={inputRef}
              value={draft}
              placeholder="输入或粘贴文本…"
              onChange={(event) => {
                invalidateInputTranslation();
                setDraft(event.target.value);
              }}
              onCompositionStart={() => {
                invalidateInputTranslation();
                setIsComposing(true);
              }}
              onCompositionEnd={() => setIsComposing(false)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  if (!isLoading) void runTranslate(inputTarget, draft.trim());
                }
              }}
            />
            <div className="popup-input-actions">
              <span>停止输入后自动翻译 · Ctrl+Enter 立即翻译</span>
              <button className="popup-btn" type="submit" disabled={!draft.trim() || isLoading || isComposing}>
                {isLoading ? "翻译中…" : "翻译"}
              </button>
            </div>
          </form>
        ) : null}
        {requestError ? <p className="popup-error" role="alert">{requestError}</p> : null}
        {capture?.error ? (
          <p className="popup-error" role="alert">
            {capture.error}
          </p>
        ) : null}
        {capture?.warning ? (
          <p className="popup-warning" role="status">
            {capture.warning}
          </p>
        ) : null}

        {sourceView === "source" && sourceText ? (
            <section className="popup-block popup-source">
              <div
                className={
                  sourceOverflowing
                    ? "popup-block-head is-collapsible"
                    : "popup-block-head"
                }
                onClick={
                  sourceOverflowing
                    ? () =>
                        setExpandedSourceText(
                          sourceExpanded ? null : sourceText ?? "",
                        )
                    : undefined
                }
                title={
                  sourceOverflowing
                    ? sourceExpanded
                      ? "收起原文"
                      : "展开原文"
                    : undefined
                }
              >
                <h2>原文</h2>
                {sourceOverflowing ? (
                  <div className="popup-meta">
                    <button
                      type="button"
                      className={
                        sourceExpanded
                          ? "popup-btn popup-btn-toggle is-expanded"
                          : "popup-btn popup-btn-toggle"
                      }
                      aria-expanded={sourceExpanded}
                      aria-controls="popup-source-text"
                      title={sourceExpanded ? "收起原文" : "展开原文"}
                      onClick={(event) => {
                        event.stopPropagation();
                        setExpandedSourceText(
                          sourceExpanded ? null : sourceText ?? "",
                        );
                      }}
                    >
                      {sourceExpanded ? "收起" : "展开"}
                    </button>
                  </div>
                ) : null}
              </div>
              <p
                ref={sourceTextRef}
                id="popup-source-text"
                className={
                  sourceOverflowing && !sourceExpanded
                    ? "is-collapsed"
                    : undefined
                }
              >
                {sourceText}
              </p>
            </section>
        ) : sourceView === "empty" ? (
          <div className="popup-empty">
            <p>选中文本后按划词热键</p>
            <span>或将指针移到文字上按 OCR 热键。Esc / 点外部可关闭。</span>
          </div>
        ) : null}

        {showEngineResults && longResultEngines.length > 1 ? (
          <div className="popup-results-tools">
            <span>{longResultEngines.length} 个长结果</span>
            <button
              type="button"
              className={
                allLongResultsExpanded
                  ? "popup-btn popup-btn-toggle is-expanded"
                  : "popup-btn popup-btn-toggle"
              }
              aria-expanded={allLongResultsExpanded}
              onClick={() => toggleAllLongResults(!allLongResultsExpanded)}
            >
              {allLongResultsExpanded ? "全部收起" : "全部展开"}
            </button>
          </div>
        ) : null}

        {showEngineResults
          ? engineResults.map((item) => {
              const copyKey = item.engine;
              const text = item.text ?? "";
              return (
                <EngineResultCard
                  key={item.engine}
                  item={item}
                  copied={copiedEngine === copyKey}
                  copyFailed={copiedEngine === `error:${copyKey}`}
                  expanded={expandedResults[copyKey] === text}
                  onToggleExpand={() =>
                    toggleEngineResult(copyKey, text)
                  }
                  onCopy={() => void copyEngineText(copyKey, text)}
                  onOverflowChange={(overflowing) =>
                    handleResultOverflow(copyKey, text, overflowing)
                  }
                />
              );
            })
          : null}

        {translation?.status === "error" && translation.error ? (
          <div
            className={
              engineResults.length === 0
                ? "popup-translate-error"
                : "popup-translate-error is-compact"
            }
            role="alert"
          >
            {engineResults.length === 0 ? (
              <p className="popup-error">{translation.error}</p>
            ) : null}
            <button
              type="button"
              className="popup-btn"
              onClick={() => void runTranslate(inputMode ? inputTarget : targetLang, inputMode ? draft.trim() : sourceText)}
            >
              重试
            </button>
          </div>
        ) : null}

        {translation?.dictionaryText && !captureFailed ? (
          <section className="popup-block popup-dict">
            <div
              className={
                dictionaryOverflowing
                  ? "popup-block-head is-collapsible"
                  : "popup-block-head"
              }
              onClick={
                dictionaryOverflowing
                  ? () =>
                      setExpandedDictionaryText(
                        dictionaryExpanded
                          ? null
                          : translation.dictionaryText ?? "",
                      )
                  : undefined
              }
              title={
                dictionaryOverflowing
                  ? dictionaryExpanded
                    ? "收起释义"
                    : "展开释义"
                  : undefined
              }
            >
              <h2>词典</h2>
              <div className="popup-meta">
                {translation.dictionarySource ? (
                  <span className="popup-chip is-soft">
                    {translation.dictionarySource}
                  </span>
                ) : null}
                {dictionaryOverflowing ? (
                  <button
                    type="button"
                    className={
                      dictionaryExpanded
                        ? "popup-btn popup-btn-toggle is-expanded"
                        : "popup-btn popup-btn-toggle"
                    }
                    aria-expanded={dictionaryExpanded}
                    aria-controls="popup-dict-text"
                    title={dictionaryExpanded ? "收起释义" : "展开释义"}
                    onClick={(event) => {
                      event.stopPropagation();
                      setExpandedDictionaryText(
                        dictionaryExpanded ? null : translation.dictionaryText ?? "",
                      );
                    }}
                  >
                    {dictionaryExpanded ? "收起" : "展开"}
                  </button>
                ) : null}
              </div>
            </div>
            <p
              ref={dictionaryTextRef}
              id="popup-dict-text"
              className={
                dictionaryOverflowing && !dictionaryExpanded
                  ? "popup-dict-text is-collapsed"
                  : "popup-dict-text"
              }
            >
              {translation.dictionaryText}
            </p>
          </section>
        ) : null}
      </div>
    </main>
  );
}

function IconClose() {
  return (
    <svg viewBox="0 0 20 20" width="14" height="14" aria-hidden="true">
      <path
        d="M5 5l10 10M15 5 5 15"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
      />
    </svg>
  );
}

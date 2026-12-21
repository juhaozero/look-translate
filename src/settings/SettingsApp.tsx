import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppConfig,
  AppInfo,
  AppPaths,
  HotkeyStatus,
  InstallRecommendedDictResult,
} from "../shared/types";
import { emptyConfig } from "../shared/types";
import type { EngineCatalogItem } from "../shared/types";
import {
  buildEngineList,
  catalogToEngineList,
  resolveActives,
  type EngineListItem,
} from "../shared/options";
import {
  IconAbout,
  IconApp,
  IconDict,
  IconGeneral,
  IconHotkey,
  IconService,
  IconTranslate,
} from "./icons";
import {
  mergePath,
  mergeRemoteConfig,
  normalizeConfig,
  serializeConfig,
  validateConfig,
} from "./configUtils";
import { GeneralPanel } from "./panels/GeneralPanel";
import { TranslatePanel } from "./panels/TranslatePanel";
import { HotkeyPanel } from "./panels/HotkeyPanel";
import { ServicePanel } from "./panels/ServicePanel";
import { DictionaryPanel } from "./panels/DictionaryPanel";
import { AboutPanel } from "./panels/AboutPanel";
import "./settings.css";

type NavId =
  | "general"
  | "translate"
  | "hotkey"
  | "service"
  | "dictionary"
  | "about";

const NAV_ITEMS: ReadonlyArray<{
  id: NavId;
  label: string;
  Icon: ComponentType<{ className?: string }>;
}> = [
  { id: "general", label: "常规设置", Icon: IconGeneral },
  { id: "translate", label: "翻译设置", Icon: IconTranslate },
  { id: "hotkey", label: "热键设置", Icon: IconHotkey },
  { id: "service", label: "服务设置", Icon: IconService },
  { id: "dictionary", label: "词典设置", Icon: IconDict },
  { id: "about", label: "关于应用", Icon: IconAbout },
];

const PAGE_TITLE: Record<NavId, string> = {
  general: "常规设置",
  translate: "翻译设置",
  hotkey: "热键设置",
  service: "服务设置",
  dictionary: "词典设置",
  about: "关于应用",
};

const NAV_IDS = new Set<string>(NAV_ITEMS.map((item) => item.id));

function asNavId(value: string | null | undefined): NavId | null {
  if (!value || !NAV_IDS.has(value)) return null;
  return value as NavId;
}

const AUTO_SAVE_MS = 450;

type DictInstallProgress = {
  downloaded: number;
  total: number | null;
};

type DictInstallProgressEvent = {
  downloadedBytes: number;
  totalBytes?: number | null;
};

export function SettingsApp() {
  const [nav, setNav] = useState<NavId>("general");
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [paths, setPaths] = useState<AppPaths | null>(null);
  const [config, setConfig] = useState<AppConfig>(emptyConfig);
  const [savedSnapshot, setSavedSnapshot] = useState("");
  const [hotkeyStatus, setHotkeyStatus] = useState<HotkeyStatus | null>(null);
  const [status, setStatus] = useState<{ tone: "ok" | "err"; text: string } | null>(
    null,
  );
  const [saving, setSaving] = useState(false);
  const [loading, setLoading] = useState(true);
  const [installingDict, setInstallingDict] = useState(false);
  const [dictInstallProgress, setDictInstallProgress] =
    useState<DictInstallProgress | null>(null);
  const [autoSaveError, setAutoSaveError] = useState<string | null>(null);
  const [editingEngine, setEditingEngine] = useState<string | null>(null);
  const [engineCatalog, setEngineCatalog] = useState<EngineListItem[] | null>(
    null,
  );

  const skipAutoSaveRef = useRef(true);
  const saveTimerRef = useRef<number | null>(null);
  const saveSeqRef = useRef(0);
  const statusClearRef = useRef<number | null>(null);
  const configRef = useRef(config);
  configRef.current = config;
  const savedSnapshotRef = useRef(savedSnapshot);
  savedSnapshotRef.current = savedSnapshot;

  const dirty = useMemo(
    () => serializeConfig(config) !== savedSnapshot && savedSnapshot.length > 0,
    [config, savedSnapshot],
  );

  const engineList = useMemo(
    () => engineCatalog ?? buildEngineList(),
    [engineCatalog],
  );

  async function refreshEngineCatalog() {
    try {
      const catalog = await invoke<EngineCatalogItem[]>("list_engines");
      setEngineCatalog(catalogToEngineList(catalog));
    } catch (error: unknown) {
      console.error(error);
      setEngineCatalog(
        buildEngineList(),
      );
    }
  }

  function showTransientOk(text: string) {
    setStatus({ tone: "ok", text });
    if (statusClearRef.current !== null) {
      window.clearTimeout(statusClearRef.current);
    }
    statusClearRef.current = window.setTimeout(() => {
      setStatus((current) =>
        current?.tone === "ok" && current.text === text ? null : current,
      );
      statusClearRef.current = null;
    }, 1600);
  }

  function applyConfigFromDisk(next: AppConfig) {
    skipAutoSaveRef.current = true;
    const normalized = normalizeConfig(next);
    const serialized = serializeConfig(normalized);
    savedSnapshotRef.current = serialized;
    setAutoSaveError(null);
    setConfig(normalized);
    setSavedSnapshot(serialized);
    window.setTimeout(() => {
      skipAutoSaveRef.current = false;
    }, 0);
  }

  /** Apply a config change pushed by the backend without losing local edits. */
  function applyRemoteConfig(remote: AppConfig) {
    const baseRaw = savedSnapshotRef.current;
    const remoteNorm = normalizeConfig(remote);
    const remoteSerialized = serializeConfig(remoteNorm);
    if (!baseRaw) {
      applyConfigFromDisk(remoteNorm);
      return;
    }
    let base: AppConfig;
    try {
      base = JSON.parse(baseRaw) as AppConfig;
    } catch {
      applyConfigFromDisk(remoteNorm);
      return;
    }
    savedSnapshotRef.current = remoteSerialized;
    setSavedSnapshot(remoteSerialized);
    setConfig((current) => {
      const merged = mergeRemoteConfig(current, base, remoteNorm);
      return serializeConfig(merged) === serializeConfig(current)
        ? current
        : merged;
    });
  }

  async function loadAll() {
    setLoading(true);
    setStatus(null);
    void invoke<string | null>("take_startup_notice")
      .then((notice) => {
        if (notice) {
          setStatus({ tone: "err", text: `配置恢复提示：${notice}` });
        }
      })
      .catch((error) => console.error(error));
    try {
      const [appInfo, appPaths, appConfig, statusInfo] = await Promise.all([
        invoke<AppInfo>("get_app_info"),
        invoke<AppPaths>("get_app_paths"),
        invoke<AppConfig>("get_config"),
        invoke<HotkeyStatus>("get_hotkey_status"),
      ]);
      setInfo(appInfo);
      setPaths(appPaths);
      applyConfigFromDisk(appConfig);
      setHotkeyStatus(statusInfo);
      await refreshEngineCatalog();
    } catch (error: unknown) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void loadAll();
    return () => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
      }
      if (statusClearRef.current !== null) {
        window.clearTimeout(statusClearRef.current);
      }
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    const unlistens: Array<() => void> = [];

    void (async () => {
      try {
        const pending = await invoke<string | null>("take_settings_nav");
        if (!disposed) {
          const next = asNavId(pending ?? undefined);
          if (next) setNav(next);
        }
      } catch (error) {
        console.error(error);
      }

      try {
        unlistens.push(
          await listen<string>("settings-navigate", (event) => {
            const next = asNavId(event.payload);
            if (next) setNav(next);
            // Drop pending so a later remount does not re-apply the same jump.
            void invoke("take_settings_nav").catch(() => undefined);
          }),
        );
      } catch (error) {
        console.error(error);
      }

      try {
        unlistens.push(
          await listen<HotkeyStatus>("hotkeys-updated", (event) => {
            setHotkeyStatus(event.payload);
          }),
        );
      } catch (error) {
        console.error(error);
      }

      try {
        unlistens.push(
          await listen<AppConfig>("config-updated", (event) => {
            applyRemoteConfig(event.payload);
          }),
        );
      } catch (error) {
        console.error(error);
      }

      try {
        unlistens.push(
          await listen<DictInstallProgressEvent>("dict-install-progress", (event) => {
            setDictInstallProgress({
              downloaded: event.payload.downloadedBytes,
              total: event.payload.totalBytes ?? null,
            });
          }),
        );
      } catch (error) {
        console.error(error);
      }
    })();

    return () => {
      disposed = true;
      for (const unlisten of unlistens) unlisten();
    };
  }, []);

  useEffect(() => {
    if (nav !== "service") {
      setEditingEngine(null);
    }
  }, [nav]);

  async function refreshHotkeyStatus() {
    try {
      const statusInfo = await invoke<HotkeyStatus>("get_hotkey_status");
      setHotkeyStatus(statusInfo);
    } catch (error) {
      console.error(error);
    }
  }

  // Settings webview can call get_hotkey_status before startup registration
  // finishes; refresh when landing on / focusing the hotkey page.
  useEffect(() => {
    if (nav === "hotkey") {
      void refreshHotkeyStatus();
    }
  }, [nav]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        unlisten = await getCurrentWindow().onFocusChanged(({ payload: focused }) => {
          if (!focused) return;
          if (nav === "hotkey") {
            void refreshHotkeyStatus();
          }
          void invoke<AppConfig>("get_config")
            .then((next) => {
              if (!disposed) applyRemoteConfig(next);
            })
            .catch((error) => console.error(error));
        });
      } catch (error) {
        console.error(error);
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [nav]);

  function scheduleAutoSave() {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
    }
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void persistConfig(configRef.current, { silentOk: true });
    }, AUTO_SAVE_MS);
  }

  useEffect(() => {
    if (loading || skipAutoSaveRef.current || !dirty) {
      return;
    }
    scheduleAutoSave();
    return () => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
    };
  }, [config, dirty, loading]);

  async function persistConfig(
    nextConfig: AppConfig,
    options?: { silentOk?: boolean },
  ) {
    const validation = validateConfig(nextConfig);
    if (validation) {
      setAutoSaveError(validation);
      setStatus({ tone: "err", text: validation });
      return false;
    }

    const seq = ++saveSeqRef.current;
    setSaving(true);
    let previousEngine: string | null = null;
    try {
      const previous = JSON.parse(savedSnapshotRef.current) as AppConfig;
      previousEngine = JSON.stringify(normalizeConfig(previous).engine);
    } catch {
      previousEngine = null;
    }
    try {
      const payload = normalizeConfig(nextConfig);
      const saved = await invoke<AppConfig>("save_config", { config: payload });
      if (seq !== saveSeqRef.current) {
        return true;
      }
      setAutoSaveError(null);
      skipAutoSaveRef.current = true;
      const savedNorm = normalizeConfig(saved);
      const savedSerialized = serializeConfig(savedNorm);
      savedSnapshotRef.current = savedSerialized;
      setConfig((current) => {
        const merged = mergeRemoteConfig(current, payload, savedNorm);
        return serializeConfig(merged) === serializeConfig(current)
          ? current
          : merged;
      });
      setSavedSnapshot(savedSerialized);
      window.setTimeout(() => {
        skipAutoSaveRef.current = false;
      }, 0);
      try {
        const statusInfo = await invoke<HotkeyStatus>("get_hotkey_status");
        if (seq === saveSeqRef.current) {
          setHotkeyStatus(statusInfo);
        }
      } catch {
        // Hotkey refresh is best-effort after save.
      }
      if (options?.silentOk) {
        const engineChanged =
          previousEngine !== null &&
          previousEngine !== JSON.stringify(savedNorm.engine);
        showTransientOk(engineChanged ? "已自动保存，翻译缓存已清空" : "已自动保存");
      }
      return true;
    } catch (error) {
      console.error(error);
      if (seq === saveSeqRef.current) {
        setAutoSaveError(String(error));
        setStatus({ tone: "err", text: String(error) });
      }
      return false;
    } finally {
      if (seq === saveSeqRef.current) {
        setSaving(false);
      }
    }
  }

  async function openPopupPreview() {
    try {
      await invoke("show_popup_window");
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function openOnboarding() {
    try {
      await invoke("show_onboarding_window");
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function pickDictionaryFile() {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "MDict", extensions: ["mdx"] }],
      });
      if (typeof selected === "string" && selected) {
        setConfig({
          ...config,
          dictionary: {
            ...config.dictionary,
            paths: mergePath(config.dictionary.paths, selected),
          },
        });
      }
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function pickDictionaryFolder() {
    try {
      const selected = await open({
        multiple: false,
        directory: true,
      });
      if (typeof selected === "string" && selected) {
        setConfig({
          ...config,
          dictionary: {
            ...config.dictionary,
            paths: mergePath(config.dictionary.paths, selected),
          },
        });
      }
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function installRecommendedDict() {
    if (installingDict) return;
    setInstallingDict(true);
    setDictInstallProgress(null);
    setStatus(null);
    try {
      const result = await invoke<InstallRecommendedDictResult>(
        "install_recommended_dict",
      );
      applyRemoteConfig(result.config);
      const appPaths = await invoke<AppPaths>("get_app_paths");
      setPaths(appPaths);
      const msg =
        result.status === "already_present"
          ? `推荐词典已存在，已写入配置：${result.relativePath}`
          : `推荐词典已安装：${result.relativePath}（约 70MB，来源 ECDICT）`;
      setStatus({ tone: "ok", text: msg });
    } catch (error) {
      console.error(error);
      const message = String(error);
      if (message.includes("已取消")) {
        setStatus({ tone: "ok", text: "已取消词典下载" });
      } else {
        setStatus({
          tone: "err",
          text: `安装推荐词典失败：${message}`,
        });
      }
    } finally {
      setInstallingDict(false);
      setDictInstallProgress(null);
    }
  }

  async function cancelInstallRecommendedDict() {
    try {
      await invoke("cancel_install_recommended_dict");
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function openConfigFile() {
    setStatus(null);
    try {
      await invoke("open_config_file");
      setStatus({
        tone: "ok",
        text: "已用系统默认程序打开 config.toml；改完后点「重新加载」。",
      });
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function reloadConfig() {
    setStatus(null);
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    saveSeqRef.current += 1;
    let previousEngine: string | null = null;
    try {
      previousEngine = JSON.stringify(
        normalizeConfig(JSON.parse(savedSnapshotRef.current) as AppConfig).engine,
      );
    } catch {
      previousEngine = null;
    }
    try {
      const next = await invoke<AppConfig>("reload_config");
      const nextNorm = normalizeConfig(next);
      const engineChanged =
        previousEngine !== null &&
        previousEngine !== JSON.stringify(nextNorm.engine);
      applyConfigFromDisk(nextNorm);
      setSaving(false);
      try {
        const statusInfo = await invoke<HotkeyStatus>("get_hotkey_status");
        setHotkeyStatus(statusInfo);
      } catch (error) {
        console.error(error);
      }
      showTransientOk(
        engineChanged ? "已重新加载配置，翻译缓存已清空" : "已重新加载配置",
      );
    } catch (error) {
      console.error(error);
      setSaving(false);
      setStatus({ tone: "err", text: String(error) });
      // Reload failed after we cancelled the pending autosave timer; make sure
      // any unsaved local edits still get persisted.
      if (
        savedSnapshotRef.current.length > 0 &&
        serializeConfig(configRef.current) !== savedSnapshotRef.current &&
        saveTimerRef.current === null
      ) {
        scheduleAutoSave();
      }
    }
  }

  async function openLogDir() {
    setStatus(null);
    try {
      await invoke("open_log_dir");
      showTransientOk("已打开日志目录");
      const appPaths = await invoke<AppPaths>("get_app_paths");
      setPaths(appPaths);
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function openDataDir() {
    setStatus(null);
    try {
      await invoke("open_data_dir");
      showTransientOk("已打开数据目录");
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  async function openExternalUrl(url: string) {
    setStatus(null);
    try {
      await invoke("open_url", { url });
    } catch (error) {
      console.error(error);
      setStatus({ tone: "err", text: String(error) });
    }
  }

  function updateGeneral<K extends keyof AppConfig["general"]>(
    key: K,
    value: AppConfig["general"][K],
  ) {
    setConfig({
      ...config,
      general: { ...config.general, [key]: value },
    });
  }

  function onEngineToggle(engineId: string, turnOn: boolean) {
    const current = resolveActives(config.engine);
    if (turnOn) {
      if (current.includes(engineId)) {
        return;
      }
      const actives = [...current, engineId];
      setConfig({
        ...config,
        engine: {
          ...config.engine,
          actives,
          active: actives[0] ?? engineId,
        },
      });
      setStatus(null);
      return;
    }
    if (current.length <= 1 && current.includes(engineId)) {
      setStatus({
        tone: "err",
        text: "请至少保留一个翻译服务",
      });
      return;
    }
    const actives = current.filter((id) => id !== engineId);
    setConfig({
      ...config,
      engine: {
        ...config.engine,
        actives,
        active: actives[0] ?? "microsoft",
      },
    });
    setStatus(null);
  }

  function selectOcrEngine(engineId: string) {
    if (config.ocr.engine === engineId) {
      return;
    }
    setConfig({
      ...config,
      ocr: { ...config.ocr, engine: engineId },
    });
    setStatus(null);
  }

  function onOcrEngineToggle(engineId: string, turnOn: boolean) {
    if (turnOn) {
      selectOcrEngine(engineId);
      return;
    }
    if (config.ocr.engine === engineId) {
      setStatus({
        tone: "err",
        text: "请先打开其他 OCR，不能关闭当前唯一识别引擎",
      });
    }
  }

  function toggleEngineEditor(engineId: string) {
    setEditingEngine((current) => (current === engineId ? null : engineId));
  }

  return (
    <div className="settings-layout">
      <aside className="settings-sidebar" aria-label="设置导航">
        <div className="settings-brand">
          <IconApp className="settings-brand-icon" />
          <div className="settings-brand-copy"><strong>Look Translate</strong><span>重建巴别塔。</span></div>
        </div>
        <nav className="settings-nav">
          {NAV_ITEMS.map(({ id, label, Icon }) => (
            <button
              key={id}
              type="button"
              className={
                nav === id ? "settings-nav-item is-active" : "settings-nav-item"
              }
              aria-current={nav === id ? "page" : undefined}
              aria-label={label}
              onClick={() => setNav(id)}
            >
              <Icon className="settings-nav-icon" />
              <span>{label}</span>
            </button>
          ))}
        </nav>
        <div className="settings-sidebar-note"><span>文字之间，自有连接</span><small>{info?.version ? `v${info.version}` : "Look Translate"}</small></div>
      </aside>

      <div className="settings-main">
        <header className="settings-main-header">
          <div>
            <span className="settings-page-kicker">LOOK TRANSLATE / {nav === "about" ? "ABOUT" : "PREFERENCES"}</span>
            <h1>{PAGE_TITLE[nav]}</h1>
            {nav === "about" ? null : loading ? (
              <p className="settings-subtle">加载中…</p>
            ) : saving ? (
              <p className="settings-subtle">自动保存中…</p>
            ) : autoSaveError && dirty ? (
              <p className="settings-subtle settings-subtle-warn">
                保存失败：{autoSaveError}{" "}
                <button
                  type="button"
                  className="settings-inline-retry"
                  onClick={() =>
                    void persistConfig(configRef.current, { silentOk: true })
                  }
                >
                  重试
                </button>
              </p>
            ) : dirty ? (
              <p className="settings-subtle">等待自动保存…</p>
            ) : (
              <p className="settings-subtle">更改后自动保存</p>
            )}
          </div>
        </header>

        <div className="settings-content">
          {nav === "general" ? (
            <GeneralPanel
              config={config}
              updateGeneral={updateGeneral}
              onOpenPopupPreview={openPopupPreview}
              onOpenOnboarding={openOnboarding}
            />
          ) : null}

          {nav === "translate" ? (
            <TranslatePanel
              config={config}
              updateGeneral={updateGeneral}
            />
          ) : null}

          {nav === "hotkey" ? (
            <HotkeyPanel
              config={config}
              updateGeneral={updateGeneral}
              hotkeyStatus={hotkeyStatus}
            />
          ) : null}

          {nav === "service" ? (
            <ServicePanel
              config={config}
              setConfig={setConfig}
              engineList={engineList}
              editingEngine={editingEngine}
              onEngineToggle={onEngineToggle}
              onSelectOcrEngine={selectOcrEngine}
              onOcrEngineToggle={onOcrEngineToggle}
              onToggleEngineEditor={toggleEngineEditor}
            />
          ) : null}

          {nav === "dictionary" ? (
            <DictionaryPanel
              config={config}
              setConfig={setConfig}
              paths={paths}
              installingDict={installingDict}
              dictInstallProgress={dictInstallProgress}
              loading={loading}
              onInstallRecommendedDict={installRecommendedDict}
              onCancelInstallRecommendedDict={cancelInstallRecommendedDict}
              onPickDictionaryFile={pickDictionaryFile}
              onPickDictionaryFolder={pickDictionaryFolder}
            />
          ) : null}

          {nav === "about" ? (
            <AboutPanel
              info={info}
              paths={paths}
              onOpenExternalUrl={openExternalUrl}
              onOpenLogDir={openLogDir}
              onOpenConfigFile={openConfigFile}
              onReloadConfig={reloadConfig}
              onOpenDataDir={openDataDir}
            />
          ) : null}

          {status ? (
            <p
              className={
                status.tone === "ok"
                  ? "settings-toast is-ok"
                  : "settings-toast is-err"
              }
              role="status"
            >
              {status.text}
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );
}

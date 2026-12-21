import type { Dispatch, SetStateAction } from "react";
import type { AppConfig, AppInfo, AppPaths, HotkeyStatus } from "../../shared/types";
import type { EngineListItem } from "../../shared/options";

export type UpdateGeneral = <K extends keyof AppConfig["general"]>(
  key: K,
  value: AppConfig["general"][K],
) => void;

export type GeneralPanelProps = {
  config: AppConfig;
  updateGeneral: UpdateGeneral;
  onOpenPopupPreview: () => void;
  onOpenOnboarding: () => void;
};

export type TranslatePanelProps = {
  config: AppConfig;
  updateGeneral: UpdateGeneral;
};

export type HotkeyPanelProps = {
  config: AppConfig;
  updateGeneral: UpdateGeneral;
  hotkeyStatus: HotkeyStatus | null;
};

export type ServicePanelProps = {
  config: AppConfig;
  setConfig: Dispatch<SetStateAction<AppConfig>>;
  engineList: EngineListItem[];
  editingEngine: string | null;
  onEngineToggle: (engineId: string, turnOn: boolean) => void;
  onSelectOcrEngine: (engineId: string) => void;
  onOcrEngineToggle: (engineId: string, turnOn: boolean) => void;
  onToggleEngineEditor: (engineId: string) => void;
};

export type DictionaryPanelProps = {
  config: AppConfig;
  setConfig: Dispatch<SetStateAction<AppConfig>>;
  paths: AppPaths | null;
  installingDict: boolean;
  dictInstallProgress: { downloaded: number; total: number | null } | null;
  loading: boolean;
  onInstallRecommendedDict: () => void;
  onCancelInstallRecommendedDict: () => void;
  onPickDictionaryFile: () => void;
  onPickDictionaryFolder: () => void;
};

export type AboutPanelProps = {
  info: AppInfo | null;
  paths: AppPaths | null;
  onOpenExternalUrl: (url: string) => void;
  onOpenLogDir: () => void;
  onOpenConfigFile: () => void;
  onReloadConfig: () => void;
  onOpenDataDir: () => void;
};

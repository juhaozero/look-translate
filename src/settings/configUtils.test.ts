import { describe, expect, it } from "vitest";
import { emptyConfig } from "../shared/types";
import { mergeRemoteConfig, validateConfig } from "./configUtils";

describe("mergeRemoteConfig", () => {
  it("applies remote changes while keeping local dirty edits", () => {
    const base = emptyConfig();
    base.engine.google_api_key = "old-key";
    base.general.hotkey_enabled = true;

    const current = structuredClone(base);
    current.engine.google_api_key = "local-key";

    const remote = structuredClone(base);
    remote.general.hotkey_enabled = false;
    remote.dictionary.paths = ["dicts/ecdict.mdx"];

    const merged = mergeRemoteConfig(current, base, remote);
    expect(merged.engine.google_api_key).toBe("local-key");
    expect(merged.general.hotkey_enabled).toBe(false);
    expect(merged.dictionary.paths).toEqual(["dicts/ecdict.mdx"]);
  });

  it("keeps the local value when both sides changed the same field", () => {
    const base = emptyConfig();
    const current = structuredClone(base);
    current.general.target_lang = "fr";
    const remote = structuredClone(base);
    remote.general.target_lang = "ja";
    expect(mergeRemoteConfig(current, base, remote).general.target_lang).toBe("fr");
  });
});

describe("validateConfig", () => {
  it("accepts default config and optional empty OCR hotkey", () => {
    expect(validateConfig(emptyConfig())).toBeNull();
    const config = emptyConfig();
    config.general.hotkey_ocr = "";
    expect(validateConfig(config)).toBeNull();
  });

  it("rejects duplicate and modifier-less hotkeys", () => {
    const duplicate = emptyConfig();
    duplicate.general.hotkey_input = duplicate.general.hotkey_translate;
    expect(validateConfig(duplicate)).toContain("不能相同");

    const bare = emptyConfig();
    bare.general.hotkey_translate = "A";
    expect(validateConfig(bare)).toContain("修饰键");
  });

  it("rejects invalid Cloudflare endpoint", () => {
    const config = emptyConfig();
    config.engine.actives = ["cloudflare"];
    config.engine.cloudflare_endpoint = "ftp://example.com";
    expect(validateConfig(config)).toContain("http://");
  });
});

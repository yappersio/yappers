// The state behind the Yapp picker (2026-11-29): the official Yapps shipped inside the app, My
// Yapps (add, update, remove), a `.xdc` file from this device, and the signed catalog with its
// GitHub notice. The picker only chooses a bundle; sending it into a chat or pinning it into a
// room stays with the caller. The catalog is never fetched before the person asks for it.

import type { VerifiedCatalogSource } from "./catalogSources";
import { refreshSavedYapps } from "./saveToMyYapps";
import { useCallback, useEffect, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  MAX_BUNDLE_BYTES,
  myYappsAddCatalog,
  myYappsAddFile,
  myYappsBundle,
  myYappsList,
  myYappsRemove,
  myYappsUpdate,
  type MyYapp,
  type MyYappsList,
} from "../../bridge/myYappsBridge";
import {
  webxdcCatalogFetch,
  type WebxdcCatalog,
  type WebxdcCatalogApp,
  type WebxdcCatalogText,
} from "../../bridge/webxdcBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";

/** The bundle a person picked, before it is sent or pinned anywhere. */
export interface YappPick {
  /** Stable identity for marking the chosen row: official/mine/catalog/file plus its id. */
  key: string;
  name: string;
  fileName: string;
  bytes: Uint8Array;
  /** Set when the choice came from the signed catalog, so App info can name its source later. */
  catalog: VerifiedCatalogSource | null;
}

export type YappPickerSource = "official" | "mine" | "catalog";

export type YappPickerStep =
  | { kind: "sources" }
  | { kind: "privacy" }
  | { kind: "loading" }
  | { kind: "list"; catalog: WebxdcCatalog }
  | { kind: "details"; catalog: WebxdcCatalog; app: WebxdcCatalogApp };

const PRIVACY_REQUIRED = "webxdc_catalog_privacy_required";
const CATALOG_UNAVAILABLE = "webxdc_catalog_unavailable";

/** A kept Yapp (official or My Yapps) as the picker hands it on. */
export async function keptYappPick(key: string, id: string, name: string, fileName: string): Promise<YappPick> {
  const bytes = await myYappsBundle(id);
  return { key, name, fileName, bytes, catalog: null };
}

/** One verified catalog app: downloaded into My Yapps, then handed on with its signed source. */
export async function catalogYappPick(
  app: WebxdcCatalogApp,
  catalog: WebxdcCatalog,
  name: string,
): Promise<YappPick> {
  const kept = await myYappsAddCatalog(app.id);
  void refreshSavedYapps();
  const bytes = await myYappsBundle(kept.id);
  return {
    key: `catalog:${app.id}`,
    name,
    fileName: kept.fileName,
    bytes,
    // The host adds from the catalog it verified last: another version than the one shown here is
    // not the bundle this entry's checksum belongs to.
    catalog: kept.version !== null && kept.version !== app.version ? null : {
      appId: app.id,
      version: app.version,
      sha256: app.sha256,
      keyFingerprint: catalog.keyFingerprint,
      bundleHash: kept.id,
    },
  };
}

/** A `.xdc` file from this device: read, kept in My Yapps, then handed on. */
export async function fileYappPick(file: File): Promise<YappPick> {
  // Refuse an oversized or empty pick before materializing its bytes.
  if (file.size === 0 || file.size > MAX_BUNDLE_BYTES) throw { code: "webxdc_invalid_bundle" };
  const bytes = new Uint8Array(await file.arrayBuffer().catch(() => {
    throw { code: "webxdc_invalid_bundle" };
  }));
  await myYappsAddFile(file.name, bytes);
  void refreshSavedYapps();
  return {
    key: `file:${file.name}:${bytes.length}`,
    name: file.name.replace(/\.xdc$/iu, ""),
    fileName: file.name,
    bytes,
    catalog: null,
  };
}

/** What the picker shows, and the actions its two columns call. */
export function useYappPicker({ onPick, source }: {
  onPick(pick: YappPick): void | Promise<void>;
  source: YappPickerSource;
}) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const [yapps, setYapps] = useState<MyYappsList | null>(null);
  const [step, setStep] = useState<YappPickerStep>({ kind: source === "catalog" ? "loading" : "sources" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The site is not published yet: the catalog is simply not there, which is not an error.
  const [catalogUnavailable, setCatalogUnavailable] = useState(false);

  const reload = useCallback(async () => {
    try {
      setYapps(await myYappsList());
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    }
  }, [locale]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // A picker that is gone hands nothing on: what it was still preparing ends with it.
  const shown = useRef(false);
  useEffect(() => {
    shown.current = true;
    return () => { shown.current = false; };
  }, []);
  async function handOn(pick: YappPick) {
    if (shown.current) await onPick(pick);
  }

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await task();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  function catalogText(value: WebxdcCatalogText): string {
    return value[locale] ?? value.en;
  }

  function bytes(value: number): string {
    return formatBytes(value, localeTag, messages.common.units);
  }

  async function pickKept(key: string, id: string, name: string, fileName: string) {
    await run(async () => {
      await handOn(await keptYappPick(key, id, name, fileName));
    });
  }

  async function pickOfficial(yapp: { id: string; name: string; fileName: string }) {
    await pickKept(`official:${yapp.id}`, yapp.id, yapp.name, yapp.fileName);
  }

  async function pickMine(yapp: MyYapp) {
    await pickKept(`mine:${yapp.id}`, yapp.id, yapp.name, yapp.fileName);
  }

  async function update(yapp: MyYapp) {
    await run(async () => {
      // A catalog source is checked against the catalog this account fetched last.
      if (yapp.source.kind === "catalog") await webxdcCatalogFetch(false);
      const outcome = await myYappsUpdate(yapp.id, false);
      void refreshSavedYapps();
      toast.show({
        tone: "positive",
        title: outcome.updated ? text.pickerUpdated(outcome.yapp.name) : text.pickerUpToDate(yapp.name),
      });
      await reload();
    });
  }

  async function remove(yapp: MyYapp) {
    await run(async () => {
      await myYappsRemove(yapp.id);
      void refreshSavedYapps();
      toast.show({ tone: "info", title: text.pickerRemoved(yapp.name) });
      await reload();
    });
  }

  async function pickFile(file: File) {
    await run(async () => {
      const picked = await fileYappPick(file);
      await reload();
      await handOn(picked);
    });
  }

  async function loadCatalog(acknowledgeIp: boolean) {
    setError(null);
    setCatalogUnavailable(false);
    setStep({ kind: "loading" });
    try {
      setStep({ kind: "list", catalog: await webxdcCatalogFetch(acknowledgeIp) });
    } catch (failure) {
      const code = commandErrorCode(failure);
      if (code === PRIVACY_REQUIRED && !acknowledgeIp) {
        setStep({ kind: "privacy" });
        return;
      }
      setStep({ kind: "sources" });
      if (code === CATALOG_UNAVAILABLE) setCatalogUnavailable(true);
      else setError(commandErrorMessage(locale, code));
    }
  }

  function openCatalog() {
    void loadCatalog(false);
  }

  // The explicit catalog shortcut takes the same privacy path as Browse in the Add tab.
  const startInCatalog = useRef(source === "catalog");
  useEffect(() => {
    if (!startInCatalog.current) return;
    startInCatalog.current = false;
    openCatalog();
  }, []);

  function confirmPrivacy() {
    void loadCatalog(true);
  }

  function closeCatalog() {
    setError(null);
    setStep({ kind: "sources" });
  }

  function openApp(catalog: WebxdcCatalog, app: WebxdcCatalogApp) {
    setError(null);
    setStep({ kind: "details", catalog, app });
  }

  function backToList() {
    setError(null);
    setStep(previous => previous.kind === "details"
      ? { kind: "list", catalog: previous.catalog }
      : { kind: "sources" });
  }

  async function addCatalog(catalog: WebxdcCatalog, app: WebxdcCatalogApp) {
    await run(async () => {
      const picked = await catalogYappPick(app, catalog, catalogText(app.name));
      await reload();
      setStep({ kind: "sources" });
      await handOn(picked);
    });
  }

  return {
    text,
    yapps,
    step,
    busy,
    error,
    catalogUnavailable,
    catalogText,
    bytes,
    pickOfficial,
    pickMine,
    update,
    remove,
    pickFile,
    openCatalog,
    confirmPrivacy,
    closeCatalog,
    openApp,
    backToList,
    addCatalog,
  };
}

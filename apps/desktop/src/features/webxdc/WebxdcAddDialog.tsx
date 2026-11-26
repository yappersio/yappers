// The Yapps picker (note 33, S4; round B): the official Yapps shipped inside the app (no network),
// My Yapps (what this account added from the catalog, an add link or a file, with Update and
// Remove), then a `.xdc` file from this device or the signed catalog. Picking one sends it into the
// chat; a file or a catalog app is kept in My Yapps as well. The catalog: a `.xdc` file from this
// device, or the signed catalog. The catalog is never fetched before the person asks for it, and the GitHub
// notice comes first for an account that has not answered it (the host keeps that answer per
// account). Catalog icons are never loaded: the window's policy keeps remote images out, so every
// app shows the same local mark. "Add to this chat" downloads, the host verifies the signed size
// and SHA-256, and the bytes go out as a new instance.

import { ChevronRight, FileUp, LayoutGrid, RefreshCw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ChangeEvent } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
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
  webxdcSendChannelInstance,
  webxdcSendInstance,
  webxdcSetChannelApp,
  type WebxdcCatalog,
  type WebxdcCatalogApp,
  type WebxdcCatalogText,
} from "../../bridge/webxdcBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { rememberCatalogSource } from "./catalogSources";
import { WebxdcAppIcon } from "./WebxdcCard";
import {
  appRoomKey,
  closeWebxdcAdd,
  refreshAppRoom,
  refreshChannelApp,
  refreshWebxdcInstances,
  useWebxdcStore,
  webxdcStore,
  type WebxdcChat,
  type WebxdcPinOptions,
} from "./webxdcStore";

/**
 * Send `bundle` into `chat` as a new app: a DM instance, a channel message that starts one (S5),
 * or an app room's pinned app (S6; `pin` says whether it keeps the room's data). Answers the
 * instance's catalog key, the id App info and the trust card's catalog badge read.
 */
async function sendApp(chat: WebxdcChat, fileName: string, bundle: Uint8Array, pin: WebxdcPinOptions): Promise<string | null> {
  if (chat.kind === "dm") {
    const instance = await webxdcSendInstance(chat.peerAccountId, fileName, bundle);
    await refreshWebxdcInstances(chat.peerAccountId);
    return instance;
  }
  if (chat.kind === "room") {
    await webxdcSetChannelApp(chat.roomId, chat.channelId, fileName, bundle, pin);
    await refreshAppRoom(chat.roomId, chat.channelId);
    return webxdcStore.getState().appRooms.get(appRoomKey(chat.roomId, chat.channelId))?.pin?.instance ?? null;
  }
  const operationId = await webxdcSendChannelInstance(chat.roomId, chat.channelId, fileName, bundle);
  const app = await refreshChannelApp(chat.roomId, chat.channelId, operationId);
  return app?.instance ?? null;
}

type Step =
  | { kind: "choose" }
  | { kind: "privacy" }
  | { kind: "loading" }
  | { kind: "list"; catalog: WebxdcCatalog }
  | { kind: "details"; catalog: WebxdcCatalog; app: WebxdcCatalogApp };

const PRIVACY_REQUIRED = "webxdc_catalog_privacy_required";

function scope(part: string) {
  return {
    "data-scope": "webxdc-add",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-add hub-has-part hub-part-${part}`,
  } as const;
}

export function WebxdcAddDialog() {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const chat = useWebxdcStore((state) => state.addTo);
  const pin = useWebxdcStore((state) => state.addPin);
  const [step, setStep] = useState<Step>({ kind: "choose" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [yapps, setYapps] = useState<MyYappsList | null>(null);
  const file = useRef<HTMLInputElement | null>(null);
  const open = chat !== null;
  const reload = useCallback(() => {
    void myYappsList().then(setYapps, () => setYapps({ official: [], yapps: [] }));
  }, []);
  useEffect(() => {
    if (open) reload();
  }, [open, reload]);
  if (chat === null) return null;
  const target = chat;
  const catalogText = (value: WebxdcCatalogText) => value[locale] ?? value.en;
  const bytes = (value: number) => formatBytes(value, localeTag, messages.common.units);

  function close() {
    setStep({ kind: "choose" });
    setError(null);
    closeWebxdcAdd();
  }

  async function sent(name: string) {
    toast.show({ tone: "positive", title: text.toastAdded(name) });
    close();
  }

  /** Send a Yapp from the official list or My Yapps into the chat. */
  async function sendKept(id: string, name: string) {
    setBusy(true);
    setError(null);
    try {
      const bundle = await myYappsBundle(id);
      await sendApp(target, bundle.fileName, bundle.bytes, pin);
      toast.show({ tone: "positive", title: text.pickerSent(name) });
      close();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function update(yapp: MyYapp) {
    setBusy(true);
    setError(null);
    try {
      // A catalog source is checked against the catalog this account fetched last.
      if (yapp.source.kind === "catalog") await webxdcCatalogFetch(false);
      const outcome = await myYappsUpdate(yapp.id, false);
      toast.show({
        tone: "positive",
        title: outcome.updated ? text.pickerUpdated(outcome.yapp.name) : text.pickerUpToDate(yapp.name),
      });
      reload();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function remove(yapp: MyYapp) {
    setBusy(true);
    setError(null);
    try {
      await myYappsRemove(yapp.id);
      toast.show({ tone: "info", title: text.pickerRemoved(yapp.name) });
      reload();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function fromFile(event: ChangeEvent<HTMLInputElement>) {
    const input = event.currentTarget;
    const picked = input.files?.[0];
    input.value = "";
    if (picked === undefined) return;
    setBusy(true);
    setError(null);
    try {
      const bundle = new Uint8Array(await picked.arrayBuffer().catch(() => {
        throw { code: "webxdc_invalid_bundle" };
      }));
      // Kept in My Yapps too, so it is in the picker next time.
      await myYappsAddFile(picked.name, bundle);
      await sendApp(target, picked.name, bundle, pin);
      await sent(picked.name.replace(/\.xdc$/iu, ""));
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function loadCatalog(acknowledgeIp: boolean) {
    setError(null);
    setStep({ kind: "loading" });
    try {
      setStep({ kind: "list", catalog: await webxdcCatalogFetch(acknowledgeIp) });
    } catch (failure) {
      const code = commandErrorCode(failure);
      if (code === PRIVACY_REQUIRED && !acknowledgeIp) {
        setStep({ kind: "privacy" });
        return;
      }
      setStep({ kind: "choose" });
      setError(commandErrorMessage(locale, code));
    }
  }

  async function add(catalog: WebxdcCatalog, app: WebxdcCatalogApp) {
    setBusy(true);
    setError(null);
    try {
      // One verified download, kept in My Yapps, then sent from there.
      const kept = await myYappsAddCatalog(app.id);
      const bundle = await myYappsBundle(kept.id);
      const instance = await sendApp(target, bundle.fileName, bundle.bytes, pin);
      if (instance !== null) rememberCatalogSource(instance, {
        appId: app.id,
        version: kept.version ?? app.version,
        sha256: app.sha256,
        keyFingerprint: catalog.keyFingerprint,
      });
      await sent(catalogText(app.name));
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  const feedback = error === null ? null : (
    <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
      className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
    >
      {error}
    </p>
  );

  let title: string = target.kind === "room" ? text.roomSetTitle(target.name) : text.yappsButton;
  let body;
  let footer = null;
  switch (step.kind) {
    case "choose":
      body = (
        <>
        {yapps === null ? (
          <div {...scope("loading")}><HubLoading size="panel" label={text.catalogLoading} step={text.catalogLoading} /></div>
        ) : (
          <>
            {yapps.official.length > 0 && (
              <section {...scope("group")} aria-label={text.pickerOfficial}>
                <h3 data-type="caption" {...scope("group-title")}>{text.pickerOfficial}</h3>
                <ul {...scope("apps")}>
                  {yapps.official.map((yapp) => (
                    <li key={yapp.id}>
                      <button type="button" {...scope("app")} disabled={busy}
                        aria-label={text.pickerSend(yapp.name)} onClick={() => void sendKept(yapp.id, yapp.name)}
                      >
                        <WebxdcAppIcon />
                        <span {...scope("app-text")}>
                          <span data-type="label" dir="auto" {...scope("app-name")}>{yapp.name}</span>
                          {yapp.description !== null && (
                            <span data-type="caption" dir="auto" {...scope("app-line")}>{yapp.description}</span>
                          )}
                        </span>
                        <span data-type="caption" data-numeric="" {...scope("app-size")}>{bytes(yapp.size)}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            <section {...scope("group")} aria-label={text.pickerMine}>
              <h3 data-type="caption" {...scope("group-title")}>{text.pickerMine}</h3>
              {yapps.yapps.length === 0 ? (
                <p data-type="caption" {...scope("group-empty")}>{text.pickerMineEmpty}</p>
              ) : (
                <ul {...scope("apps")}>
                  {yapps.yapps.map((yapp) => (
                    <li key={yapp.id} {...scope("mine")}>
                      <button type="button" {...scope("app")} disabled={busy}
                        aria-label={text.pickerSend(yapp.name)} onClick={() => void sendKept(yapp.id, yapp.name)}
                      >
                        <WebxdcAppIcon />
                        <span {...scope("app-text")}>
                          <span data-type="label" dir="auto" {...scope("app-name")}>{yapp.name}</span>
                          <span data-type="caption" dir="auto" {...scope("app-line")}>
                            {[yapp.version, bytes(yapp.size)].filter((part) => part !== null).join(" · ")}
                          </span>
                        </span>
                      </button>
                      {yapp.source.kind === "file" ? (
                        // A file has no source to update from; its slot stays, so every row lines up.
                        <span aria-hidden="true" {...scope("mine-gap")} />
                      ) : (
                        <HubIconButton label={text.pickerUpdate} size="sm" disabled={busy}
                          icon={<RefreshCw aria-hidden="true" />} onClick={() => void update(yapp)}
                        />
                      )}
                      <HubIconButton label={text.pickerRemove} size="sm" disabled={busy}
                        icon={<Trash2 aria-hidden="true" />} onClick={() => void remove(yapp)}
                      />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}
        <h3 data-type="caption" {...scope("group-title")}>{text.pickerMore}</h3>
        <ul {...scope("choices")}>
          <li>
            <button type="button" {...scope("choice")} aria-busy={busy || undefined} disabled={busy}
              onClick={() => file.current?.click()}
            >
              <span {...scope("choice-icon")} aria-hidden="true"><FileUp focusable={false} /></span>
              <span {...scope("choice-text")}>
                <span data-type="label">{text.addFromFile}</span>
                <span data-type="caption">{text.addFromFileLine}</span>
              </span>
              <ChevronRight aria-hidden="true" focusable={false} />
            </button>
          </li>
          <li>
            <button type="button" {...scope("choice")} disabled={busy} onClick={() => void loadCatalog(false)}>
              <span {...scope("choice-icon")} aria-hidden="true"><LayoutGrid focusable={false} /></span>
              <span {...scope("choice-text")}>
                <span data-type="label">{text.addCatalog}</span>
                <span data-type="caption">{text.addCatalogLine}</span>
              </span>
              <ChevronRight aria-hidden="true" focusable={false} />
            </button>
          </li>
          <input ref={file} type="file" accept=".xdc" hidden tabIndex={-1} onChange={(event) => void fromFile(event)} />
        </ul>
        </>
      );
      break;
    case "privacy":
      title = text.privacyTitle;
      body = <p {...scope("privacy")} data-type="body">{text.privacyText}</p>;
      footer = (
        <>
          <HubButton variant="secondary" onClick={() => setStep({ kind: "choose" })}>{messages.common.back}</HubButton>
          <HubButton variant="primary" onClick={() => void loadCatalog(true)}>{text.privacyConfirm}</HubButton>
        </>
      );
      break;
    case "loading":
      title = text.catalogTitle;
      body = <div {...scope("loading")}><HubLoading size="panel" label={text.catalogLoading} step={text.catalogLoading} /></div>;
      break;
    case "list":
      title = text.catalogTitle;
      body = step.catalog.apps.length === 0 ? (
        <p {...scope("empty")} data-type="body">{text.catalogEmpty}</p>
      ) : (
        <ul {...scope("apps")}>
          {step.catalog.apps.map((app) => (
            <li key={app.id}>
              <button type="button" {...scope("app")} data-supported={app.supported ? undefined : "false"}
                onClick={() => setStep({ kind: "details", catalog: step.catalog, app })}
              >
                <WebxdcAppIcon />
                <span {...scope("app-text")}>
                  <span data-type="label" {...scope("app-name")}>{catalogText(app.name)}</span>
                  <span data-type="caption" {...scope("app-line")}>
                    {app.supported ? catalogText(app.description) : text.catalogNeedsNewer}
                  </span>
                </span>
                <span data-type="caption" data-numeric="" {...scope("app-size")}>{bytes(app.size)}</span>
              </button>
            </li>
          ))}
        </ul>
      );
      footer = <HubButton variant="secondary" onClick={() => setStep({ kind: "choose" })}>{messages.common.back}</HubButton>;
      break;
    case "details": {
      const { app, catalog } = step;
      title = catalogText(app.name);
      body = (
        <div {...scope("details")}>
          <div {...scope("details-head")}>
            <WebxdcAppIcon />
            <p data-type="body">{catalogText(app.description)}</p>
          </div>
          <dl data-scope="message-info" data-part="list" data-webxdc="" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list">
            {([
              [text.catalogVersion, app.version],
              [text.catalogSize, bytes(app.size)],
              [text.catalogLicence, app.licence],
              [text.catalogSource, app.source],
              [text.catalogChecksum, app.sha256],
            ] as const).map(([label, value]) => (
              <div key={label} data-scope="message-info" data-part="row" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-row">
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
        </div>
      );
      footer = (
        <>
          <HubButton variant="secondary" disabled={busy} onClick={() => setStep({ kind: "list", catalog })}>
            {messages.common.back}
          </HubButton>
          <HubButton variant="primary" disabled={!app.supported} state={Boolean(busy) ? "busy" : "idle"} busyLabel={text.catalogAdding}
            onClick={() => void add(catalog, app)}
          >
            {app.supported ? text.catalogAdd : text.catalogNeedsNewer}
          </HubButton>
        </>
      );
      break;
    }
  }

  return (
    <HubDialog open onClose={close} size="sm" title={title} titleWrap closeLabel={messages.common.close}
      dismissLocked={busy} busy={busy} feedback={feedback} footer={footer}
    >
      {body}
    </HubDialog>
  );
}

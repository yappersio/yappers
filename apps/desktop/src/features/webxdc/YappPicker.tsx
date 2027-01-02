// The Yapp picker shared by Add app and Create channel (2026-11-29): Official (the Yapps shipped
// inside the app), Mine (My Yapps) and Add (the signed catalog and a `.xdc` file from this device,
// by button or drop). Only the list area scrolls. It picks a bundle only; the dialog that owns it
// sends or pins the choice. Where the owner offers it, a Recent tab (2026-12-14) shows the
// composer history's own session list (`MyYappsList`); a row there opens that session where it
// lives and closes the picker.

import { ChevronRight, FileUp, LayoutGrid, RefreshCw, Trash2 } from "lucide-react";
import { useRef, useState, type ChangeEvent, type DragEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { WebxdcAppIcon } from "./WebxdcCard";
import { MyYappsList } from "./MyYappsMenu";
import { useYappPicker, type YappPick, type YappPickerSource } from "./useYappPicker";

function scope(part: string) {
  return {
    "data-scope": "webxdc-add",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-add hub-has-part hub-part-${part}`,
  } as const;
}

export type YappPickerTab = "official" | "recent" | "mine" | "add";

/** The Recent tab, where the picker's owner offers it (a chat's Add app, not Create channel). */
export interface YappPickerRecent {
  accountId: string;
  /** Closes the picker: a Recent row opens its session where it lives. */
  close(): void;
}

export type YappPickerModel = ReturnType<typeof useYappPicker>;

export interface YappPickerProps {
  source?: YappPickerSource;
  /** The choice to mark, when the owner keeps one (Create channel does; Add app closes on send). */
  selected: YappPick | null;
  onPick(pick: YappPick): void | Promise<void>;
  /** The dialog's own action (sending or pinning) is in flight. */
  busy?: boolean;
  /** The catalog details' primary action; defaults to Add to this chat. */
  addLabel?: string;
  recent?: YappPickerRecent | null;
}

export function YappPicker({ source = "official", selected, onPick, busy = false, addLabel, recent = null }: YappPickerProps) {
  const model = useYappPicker({ onPick, source });
  return <YappPickerView model={model} selected={selected} busy={busy} addLabel={addLabel} recent={recent}
    initialTab={source === "catalog" ? "add" : source} />;
}

/** The picker as `model` shows it, presentational (the container runs `useYappPicker`). */
export function YappPickerView({
  model,
  selected,
  busy = false,
  addLabel,
  initialTab = "official",
  recent = null,
}: {
  model: YappPickerModel;
  selected: YappPick | null;
  busy?: boolean;
  addLabel?: string;
  initialTab?: YappPickerTab;
  recent?: YappPickerRecent | null;
}) {
  const { messages } = useI18n();
  const text = model.text;
  const [tab, setTab] = useState<YappPickerTab>(initialTab);
  const file = useRef<HTMLInputElement | null>(null);
  const [dragging, setDragging] = useState(false);
  const blocked = busy || model.busy;
  const catalogAction = addLabel ?? text.catalogAdd;

  function drop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    setDragging(false);
    if (blocked) return;
    const dropped = Array.from(event.dataTransfer.files)
      .find((candidate) => candidate.name.toLowerCase().endsWith(".xdc"));
    if (dropped !== undefined) void model.pickFile(dropped);
  }

  function chooseFile(event: ChangeEvent<HTMLInputElement>) {
    const input = event.currentTarget;
    const picked = input.files?.[0];
    input.value = "";
    if (picked !== undefined && !blocked) void model.pickFile(picked);
  }

  /** Rows in the loaded list's geometry, so the pane holds its height while My Yapps loads. */
  function listSkeleton() {
    if (model.error !== null) return null;
    return (
      <div {...scope("skeleton")} aria-busy="true" data-state="loading">
        <HubVisuallyHidden>{text.catalogLoading}</HubVisuallyHidden>
        {[0, 1, 2].map((index) => (
          <div key={index} {...scope("skeleton-row")} aria-hidden="true">
            <span {...scope("skeleton-icon")}><HubSkeleton shape="rect" /></span>
            <span {...scope("skeleton-text")}>
              <HubSkeleton shape="line" width="medium" />
            </span>
            <HubSkeleton shape="line" width="short" />
          </div>
        ))}
      </div>
    );
  }

  function catalogSkeleton() {
    return (
      <div {...scope("catalog-pane")} aria-busy="true" data-state="loading">
        <p data-type="caption" {...scope("group-title")}>{text.catalogTitle}</p>
        <HubVisuallyHidden>{text.catalogLoading}</HubVisuallyHidden>
        <div {...scope("skeleton")}>
          {[0, 1, 2].map((index) => (
            <div key={index} {...scope("skeleton-row")}>
              <span {...scope("skeleton-icon")}><HubSkeleton shape="rect" /></span>
              <span {...scope("skeleton-text")}>
                <HubSkeleton shape="line" width="medium" />
              </span>
              <HubSkeleton shape="line" width="short" />
            </div>
          ))}
        </div>
        <div {...scope("actions")}>
          <HubSkeleton shape="rect" width="short" />
        </div>
      </div>
    );
  }

  function official() {
    if (model.yapps === null) return listSkeleton();
    if (model.yapps.official.length === 0) {
      return <p data-type="caption" {...scope("group-empty")}>{text.catalogEmpty}</p>;
    }
    return (
      <ul {...scope("apps")}>
        {model.yapps.official.map((yapp) => {
          const key = `official:${yapp.id}`;
          return (
            <li key={yapp.id}>
              <button type="button" {...scope("app")} disabled={blocked}
                aria-label={text.pickerChoose(yapp.name)}
                aria-pressed={selected?.key === key}
                data-state={selected?.key === key ? "selected" : undefined}
                onClick={() => void model.pickOfficial(yapp)}
              >
                <WebxdcAppIcon size="sm" icon={{ kind: "held", id: yapp.id }} />
                <span {...scope("app-text")}>
                  <span data-type="row-title" dir="auto" {...scope("app-name")}>{yapp.name}</span>
                  {yapp.description !== null && (
                    <span data-type="caption" dir="auto" {...scope("app-line")}>{yapp.description}</span>
                  )}
                </span>
                <span data-type="caption" data-numeric="" {...scope("app-size")}>{model.bytes(yapp.size)}</span>
              </button>
            </li>
          );
        })}
      </ul>
    );
  }

  function mine() {
    if (model.yapps === null) return listSkeleton();
    if (model.yapps.yapps.length === 0) {
      return <p data-type="caption" {...scope("group-empty")}>{text.pickerMineEmpty}</p>;
    }
    return (
      <ul {...scope("apps")}>
        {model.yapps.yapps.map((yapp) => {
          const key = `mine:${yapp.id}`;
          return (
            <li key={yapp.id} {...scope("mine")}>
              <button type="button" {...scope("app")} disabled={blocked}
                aria-label={text.pickerChoose(yapp.name)}
                aria-pressed={selected?.key === key}
                data-state={selected?.key === key ? "selected" : undefined}
                onClick={() => void model.pickMine(yapp)}
              >
                <WebxdcAppIcon size="sm" icon={{ kind: "held", id: yapp.id }} />
                <span {...scope("app-text")}>
                  <span data-type="row-title" dir="auto" {...scope("app-name")}>{yapp.name}</span>
                </span>
                <span data-type="caption" data-numeric="" {...scope("app-size")}>
                  {[yapp.version, model.bytes(yapp.size)].filter((part) => part !== null).join(" · ")}
                </span>
              </button>
              {yapp.source.kind === "file" ? (
                // A file has no source to update from; its slot stays, so every row lines up.
                <span aria-hidden="true" {...scope("mine-gap")} />
              ) : (
                <HubIconButton label={text.pickerUpdate} size="sm" disabled={blocked}
                  icon={<RefreshCw aria-hidden="true" />} onClick={() => void model.update(yapp)}
                />
              )}
              <HubIconButton label={text.pickerRemove} size="sm" disabled={blocked}
                icon={<Trash2 aria-hidden="true" />} onClick={() => void model.remove(yapp)}
              />
            </li>
          );
        })}
      </ul>
    );
  }

  /** The Add tab's start: browse the catalog, or hand over a `.xdc` file. */
  function addSources() {
    return (
      <div {...scope("sources")}>
        {model.catalogUnavailable && (
          <p data-type="caption" role="status" {...scope("group-empty")}>{text.catalogUnavailable}</p>
        )}
        <ul {...scope("choices")}>
          <li>
            <button type="button" {...scope("choice")} aria-busy={blocked || undefined} disabled={blocked}
              onClick={model.openCatalog}
            >
              <span {...scope("choice-icon")} aria-hidden="true"><LayoutGrid focusable={false} /></span>
              <span {...scope("choice-text")}>
                <span data-type="row-title">{text.addCatalog}</span>
                <span data-type="caption">{text.addCatalogLine}</span>
              </span>
              <ChevronRight aria-hidden="true" focusable={false} />
            </button>
          </li>
        </ul>
        <div {...scope("drop")} data-state={dragging ? "over" : undefined}
          onDragEnter={(event) => { event.preventDefault(); setDragging(!blocked); }}
          onDragOver={(event) => { event.preventDefault(); event.dataTransfer.dropEffect = blocked ? "none" : "copy"; }}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
          }}
          onDrop={drop}
        >
          <span {...scope("drop-icon")} aria-hidden="true"><FileUp focusable={false} /></span>
          <span {...scope("drop-text")}>
            <span data-type="body" {...scope("drop-line")}>{text.addFromFileLine}</span>
            {!isMobileRuntime() && <span data-type="caption" {...scope("drop-line")}>{text.pickerDrop}</span>}
          </span>
          <HubButton variant="secondary" size="sm" disabled={blocked} onClick={() => file.current?.click()}>
            {text.addFromFile}
          </HubButton>
          <input ref={file} type="file" accept=".xdc" hidden tabIndex={-1} onChange={chooseFile} />
        </div>
      </div>
    );
  }

  function catalog() {
    switch (model.step.kind) {
      case "sources":
        return addSources();
      case "privacy":
        return (
          <div {...scope("catalog-pane")}>
            <h4 data-type="row-title" {...scope("group-title")}>{text.privacyTitle}</h4>
            <p {...scope("privacy")} data-type="body">{text.privacyText}</p>
            <div {...scope("actions")}>
              <HubButton variant="secondary" size="sm" onClick={model.closeCatalog}>{messages.common.back}</HubButton>
              <HubButton variant="primary" size="sm" onClick={model.confirmPrivacy}>{text.privacyConfirm}</HubButton>
            </div>
          </div>
        );
      case "loading":
        return catalogSkeleton();
      case "list": {
        const catalog = model.step.catalog;
        return (
          <div {...scope("catalog-pane")}>
            <p data-type="caption" {...scope("group-title")}>{text.catalogTitle}</p>
            {catalog.apps.length === 0 ? (
              <p {...scope("empty")} data-type="body">{text.catalogEmpty}</p>
            ) : (
              <ul {...scope("apps")}>
                {catalog.apps.map((app) => {
                  const key = `catalog:${app.id}`;
                  return (
                    <li key={app.id}>
                      <button type="button" {...scope("app")} data-supported={app.supported ? undefined : "false"}
                        aria-label={text.pickerChoose(model.catalogText(app.name))}
                        aria-pressed={selected?.key === key}
                        data-state={selected?.key === key ? "selected" : undefined}
                        onClick={() => model.openApp(catalog, app)}
                      >
                        <WebxdcAppIcon size="sm" />
                        <span {...scope("app-text")}>
                          <span data-type="row-title" {...scope("app-name")}>{model.catalogText(app.name)}</span>
                          <span data-type="caption" {...scope("app-line")}>
                            {app.supported ? model.catalogText(app.description) : text.catalogNeedsNewer}
                          </span>
                        </span>
                        <span data-type="caption" data-numeric="" {...scope("app-size")}>{model.bytes(app.size)}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
            <div {...scope("actions")}>
              <HubButton variant="secondary" size="sm" onClick={model.closeCatalog}>{messages.common.back}</HubButton>
            </div>
          </div>
        );
      }
      case "details": {
        const { app, catalog: entry } = model.step;
        return (
          <div {...scope("details")}>
            <div {...scope("details-head")}>
              <WebxdcAppIcon />
              <div>
                <p data-type="row-title" dir="auto">{model.catalogText(app.name)}</p>
                <p data-type="body">{model.catalogText(app.description)}</p>
              </div>
            </div>
            <dl data-scope="message-info" data-part="list" data-webxdc="" className="hub-has-scope hub-scope-message-info hub-has-part hub-part-list">
              {([
                [text.catalogVersion, app.version],
                [text.catalogSize, model.bytes(app.size)],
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
            <div {...scope("actions")}>
              <HubButton variant="secondary" disabled={blocked} onClick={model.backToList}>
                {messages.common.back}
              </HubButton>
              <HubButton variant="primary" disabled={!app.supported} state={model.busy ? "busy" : "idle"}
                busyLabel={text.catalogAdding} onClick={() => void model.addCatalog(entry, app)}
              >
                {app.supported ? catalogAction : text.catalogNeedsNewer}
              </HubButton>
            </div>
          </div>
        );
      }
    }
  }

  return (
    <div {...scope("picker")}>
      {model.error !== null && (
        <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
        >
          {model.error}
        </p>
      )}
      {selected !== null && (
        <div {...scope("picked")} data-state="selected" role="status">
          <WebxdcAppIcon size="sm" />
          <span data-type="row-title" dir="auto">{text.pickerSelected(selected.name)}</span>
        </div>
      )}
      <HubTabs
        label={text.pickerTabs}
        closeLabel={() => ""}
        value={tab}
        onValueChange={(next) => setTab(next as YappPickerTab)}
        items={[
          { id: "official", label: text.pickerOfficial, content: <div {...scope("pane")}>{official()}</div> },
          ...(recent === null ? [] : [{
            id: "recent",
            label: text.pickerRecent,
            // Mounted only while shown: the list reads its pages and listens for updates while open.
            content: <div {...scope("pane")} data-tab="recent">
              {tab === "recent" && <MyYappsList accountId={recent.accountId} close={() => recent.close()} />}
            </div>,
          }]),
          { id: "mine", label: text.pickerMine, content: <div {...scope("pane")}>{mine()}</div> },
          { id: "add", label: text.pickerAdd, content: <div {...scope("pane")}>{catalog()}</div> },
        ]}
      />
    </div>
  );
}

// The Yapp picker shared by Add app and Create channel (2026-11-29): the official Yapps shipped
// inside the app, My Yapps, a `.xdc` file from this device (button or drop), and the signed
// catalog. It picks a bundle only; the dialog that owns it sends or pins the choice.

import { ChevronRight, FileUp, LayoutGrid, RefreshCw, Trash2 } from "lucide-react";
import { useId, useRef, useState, type ChangeEvent, type DragEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { WebxdcAppIcon } from "./WebxdcCard";
import { useYappPicker, type YappPick } from "./useYappPicker";

function scope(part: string) {
  return {
    "data-scope": "webxdc-add",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-add hub-has-part hub-part-${part}`,
  } as const;
}

export type YappPickerModel = ReturnType<typeof useYappPicker>;

export interface YappPickerProps {
  /** The choice to mark, when the owner keeps one (Create channel does; Add app closes on send). */
  selected: YappPick | null;
  onPick(pick: YappPick): void | Promise<void>;
  /** The dialog's own action (sending or pinning) is in flight. */
  busy?: boolean;
  /** Two columns at wide widths, stacking under about 500 px; a single column when false. */
  columns?: boolean;
  /** The catalog details' primary action; defaults to Add to this chat. */
  addLabel?: string;
}

export function YappPicker({ selected, onPick, busy = false, columns = false, addLabel }: YappPickerProps) {
  const model = useYappPicker({ onPick });
  return <YappPickerView model={model} selected={selected} busy={busy} columns={columns} addLabel={addLabel} />;
}

/** The picker as `model` shows it, presentational (the container runs `useYappPicker`). */
export function YappPickerView({
  model,
  selected,
  busy = false,
  columns = false,
  addLabel,
}: {
  model: YappPickerModel;
  selected: YappPick | null;
  busy?: boolean;
  columns?: boolean;
  addLabel?: string;
}) {
  const { messages } = useI18n();
  const text = model.text;
  const catalogTitleId = useId();
  const fileTitleId = useId();
  const file = useRef<HTMLInputElement | null>(null);
  const [dragging, setDragging] = useState(false);
  const blocked = busy || model.busy;
  const catalogAction = addLabel ?? text.catalogAdd;

  function drop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    setDragging(false);
    const dropped = Array.from(event.dataTransfer.files)
      .find((candidate) => candidate.name.toLowerCase().endsWith(".xdc"));
    if (dropped !== undefined) void model.pickFile(dropped);
  }

  function chooseFile(event: ChangeEvent<HTMLInputElement>) {
    const input = event.currentTarget;
    const picked = input.files?.[0];
    input.value = "";
    if (picked !== undefined) void model.pickFile(picked);
  }

  /** Two rows per source, the same geometry as the loaded list, so the dialog holds its height. */
  function sourcesSkeleton() {
    return (
      <div {...scope("sources")} aria-busy="true" data-state="loading">
        <HubVisuallyHidden>{text.catalogLoading}</HubVisuallyHidden>
        {[text.pickerOfficial, text.pickerMine].map((title) => (
          <section key={title} {...scope("group")} aria-hidden="true">
            <h4 data-type="caption" {...scope("group-title")}>{title}</h4>
            <div {...scope("skeleton")}>
              {[0, 1].map((index) => (
                <div key={index} {...scope("skeleton-row")}>
                  <span {...scope("skeleton-icon")}><HubSkeleton shape="rect" /></span>
                  <span {...scope("skeleton-text")}>
                    <HubSkeleton shape="line" width="medium" />
                    <HubSkeleton shape="line" width="long" />
                  </span>
                  <HubSkeleton shape="line" width="short" />
                </div>
              ))}
            </div>
          </section>
        ))}
        <h4 data-type="caption" {...scope("group-title")}>{text.pickerMore}</h4>
        <HubSkeleton shape="rect" width="full" />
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
                <HubSkeleton shape="line" width="long" />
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

  function sources() {
    if (model.yapps === null) return sourcesSkeleton();
    return (
      <div {...scope("sources")}>
        {model.yapps.official.length > 0 && (
          <section {...scope("group")} aria-label={text.pickerOfficial}>
            <h4 data-type="caption" {...scope("group-title")}>{text.pickerOfficial}</h4>
            <ul {...scope("apps")}>
              {model.yapps.official.map((yapp) => {
                const key = `official:${yapp.id}`;
                return (
                  <li key={yapp.id}>
                    <button type="button" {...scope("app")} disabled={blocked}
                      aria-label={text.pickerChoose(yapp.name)}
                      aria-pressed={selected?.key === key}
                      data-state={selected?.key === key ? "selected" : undefined}
                      onClick={() => void model.pickOfficial(yapp.id, yapp.name)}
                    >
                      <WebxdcAppIcon />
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
          </section>
        )}
        <section {...scope("group")} aria-label={text.pickerMine}>
          <h4 data-type="caption" {...scope("group-title")}>{text.pickerMine}</h4>
          {model.yapps.yapps.length === 0 ? (
            <p data-type="caption" {...scope("group-empty")}>{text.pickerMineEmpty}</p>
          ) : (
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
                      <WebxdcAppIcon />
                      <span {...scope("app-text")}>
                        <span data-type="row-title" dir="auto" {...scope("app-name")}>{yapp.name}</span>
                        <span data-type="caption" dir="auto" {...scope("app-line")}>
                          {[yapp.version, model.bytes(yapp.size)].filter((part) => part !== null).join(" · ")}
                        </span>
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
          )}
        </section>
        <h4 data-type="caption" {...scope("group-title")}>{text.pickerMore}</h4>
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
      </div>
    );
  }

  function catalog() {
    switch (model.step.kind) {
      case "sources":
        return sources();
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
                        <WebxdcAppIcon />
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
    <div {...scope("picker")} data-layout={columns ? "columns" : "stacked"}>
      {model.error !== null && (
        <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
        >
          {model.error}
        </p>
      )}
      {selected !== null && (
        <div {...scope("picked")} data-state="selected" role="status">
          <WebxdcAppIcon />
          <span data-type="row-title" dir="auto">{text.pickerSelected(selected.name)}</span>
        </div>
      )}
      <div {...scope("picker-grid")}>
        <section {...scope("picker-column")} aria-labelledby={catalogTitleId}>
          <h3 id={catalogTitleId} {...scope("picker-title")}>{text.pickerTitle}</h3>
          {catalog()}
        </section>
        <section {...scope("picker-column")} aria-labelledby={fileTitleId}>
          <h3 id={fileTitleId} {...scope("picker-title")}>{text.pickerFileTitle}</h3>
          <div {...scope("drop")} data-state={dragging ? "over" : undefined}
            onDragEnter={(event) => { event.preventDefault(); setDragging(true); }}
            onDragOver={(event) => { event.preventDefault(); event.dataTransfer.dropEffect = "copy"; }}
            onDragLeave={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
            }}
            onDrop={drop}
          >
            <span {...scope("drop-icon")} aria-hidden="true"><FileUp focusable={false} /></span>
            <p data-type="body" {...scope("drop-line")}>{text.addFromFileLine}</p>
            {!isMobileRuntime() && <p data-type="caption" {...scope("drop-line")}>{text.pickerDrop}</p>}
            <HubButton variant="secondary" size="sm" disabled={blocked} onClick={() => file.current?.click()}>
              {text.addFromFile}
            </HubButton>
            <input ref={file} type="file" accept=".xdc" hidden tabIndex={-1} onChange={chooseFile} />
          </div>
        </section>
      </div>
    </div>
  );
}

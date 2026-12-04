import { Download, RefreshCw, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  stickerCatalogCover,
  stickerCatalogFetch,
  stickerCatalogInstall,
  type StickerCatalog,
  type StickerCatalogPack,
} from "../../bridge/stickerCatalogBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import {
  usePersonalStickers,
  type CatalogPackInstall,
  type PersonalPack,
} from "./personalStickerStore";
import { installedCatalogPack, compareCatalogVersions } from "./stickerCatalogUpdates";
import { StickerImage, stickerSource, useNearView, type StickerSource } from "./StickerImage";

const PRIVACY_REQUIRED = "sticker_catalog_privacy_required";

/**
 * The renderer side of an install: the pack joins the document only after the
 * host stored every blob. A failure here (including the host's batch
 * rollback) leaves the person's existing packs and stickers untouched.
 */
export async function installCatalogPack(
  id: string,
  deps: {
    install(id: string): Promise<CatalogPackInstall>;
    upsert(pack: CatalogPackInstall): void;
  } = {
    install: stickerCatalogInstall,
    upsert: (pack) => usePersonalStickers.getState().upsertCatalogPack(pack),
  },
): Promise<void> {
  const installed = await deps.install(id);
  deps.upsert(installed);
}

type Step =
  | { kind: "loading" }
  | { kind: "privacy" }
  | { kind: "list"; catalog: StickerCatalog }
  | { kind: "failed"; code: string };

/**
 * Get more packs: the signed catalog, on the person's action only. First the
 * privacy notice, then every pack with its cover, title, author, license and
 * size, and Add, Update or Remove. Removing a pack never deletes a sticker
 * already sent in a chat.
 */
export function StickerCatalogDialog({ open, onClose }: { open: boolean; onClose(): void }) {
  const { locale, messages } = useI18n();
  const text = messages.expressions.catalog;
  const document = usePersonalStickers((state) => state.document);
  const confirm = useConfirm();
  const [step, setStep] = useState<Step>({ kind: "loading" });
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = async (acknowledgeIp: boolean) => {
    setError(null);
    setStep({ kind: "loading" });
    try {
      const catalog = await stickerCatalogFetch(acknowledgeIp);
      setStep({ kind: "list", catalog });
    } catch (failure) {
      const code = commandErrorCode(failure);
      if (code === PRIVACY_REQUIRED && !acknowledgeIp) {
        setStep({ kind: "privacy" });
        return;
      }
      setStep({ kind: "failed", code });
    }
  };

  useEffect(() => {
    if (!open) return;
    void load(false);
    // The dialog opens fresh each time; load is stable enough for this effect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const catalogTitle = (pack: StickerCatalogPack) => pack.title[locale] ?? pack.title.en;

  const install = async (pack: StickerCatalogPack, update: boolean) => {
    setBusy(pack.id);
    setError(null);
    try {
      await installCatalogPack(pack.id);
      toast.show({
        tone: "positive",
        title: update ? text.updated(catalogTitle(pack)) : text.added(catalogTitle(pack)),
        owner: "expressions",
      });
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (pack: StickerCatalogPack) => {
    const installed = installedCatalogPack(document.packs, pack.id);
    if (installed === undefined) return;
    const answer = await confirm({
      title: text.removeConfirmTitle(catalogTitle(pack)),
      description: text.removeConfirmBody,
      confirmLabel: text.remove,
      tone: "danger",
    });
    if (answer.status !== "confirmed") return;
    usePersonalStickers.getState().deletePack(installed.id);
    toast.show({ tone: "info", title: text.removed(catalogTitle(pack)), owner: "expressions" });
  };

  const footer =
    step.kind === "privacy" ? (
      <>
        <HubButton type="button" variant="secondary" onClick={onClose}>{messages.common.cancel}</HubButton>
        <HubButton type="button" variant="primary" onClick={() => void load(true)}>{text.privacyConfirm}</HubButton>
      </>
    ) : (
      <HubButton type="button" variant="secondary" onClick={onClose}>{messages.common.close}</HubButton>
    );

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={messages.expressions.catalog.title}
      closeLabel={messages.common.close}
      size="md"
      mobilePresentation="page"
      dismissLocked={busy !== null}
      busy={busy !== null}
      feedback={error === null ? null : <p data-type="body" role="alert">{error}</p>}
      footer={footer}
    >
      {step.kind === "privacy" && (
        <div className="hub-sticker-catalog-privacy">
          <p data-type="body">{text.privacyBody}</p>
        </div>
      )}
      {step.kind === "loading" && (
        <HubLoading size="panel" label={text.loading} step={text.loading} />
      )}
      {step.kind === "failed" && (
        <p data-type="body" className="hub-sticker-catalog-note">
          {commandErrorMessage(locale, step.code)}
        </p>
      )}
      {step.kind === "list" && (
        <StickerCatalogList
          catalog={step.catalog}
          packs={document.packs}
          busy={busy}
          onAdd={(pack) => void install(pack, false)}
          onUpdate={(pack) => void install(pack, true)}
          onRemove={(pack) => void remove(pack)}
        />
      )}
    </HubDialog>
  );
}

/** The verified list itself, separated so its states can be rendered directly. */
export function StickerCatalogList({
  catalog,
  packs,
  busy,
  onAdd,
  onUpdate,
  onRemove,
}: {
  catalog: StickerCatalog;
  packs: readonly PersonalPack[];
  busy: string | null;
  onAdd(pack: StickerCatalogPack): void;
  onUpdate(pack: StickerCatalogPack): void;
  onRemove(pack: StickerCatalogPack): void;
}) {
  const { locale, localeTag, messages } = useI18n();
  const text = messages.expressions.catalog;
  const catalogTitle = (pack: StickerCatalogPack) => pack.title[locale] ?? pack.title.en;
  if (catalog.packs.length === 0) {
    return <p data-type="body" className="hub-sticker-catalog-note">{text.empty}</p>;
  }
  return (
    <ul className="hub-sticker-catalog-list">
      {catalog.packs.map((pack) => {
        const installed = installedCatalogPack(packs, pack.id);
        const update = installed !== undefined && installed.catalog !== undefined
          && compareCatalogVersions(pack.version, installed.catalog.version) > 0;
        return (
          <li key={pack.id} className="hub-sticker-catalog-row">
            <CatalogCover pack={pack} />
            <div className="hub-sticker-catalog-text">
              <span data-type="row-title" dir="auto">{catalogTitle(pack)}</span>
              <span data-type="caption" dir="auto">{text.byline(pack.author, pack.license)}</span>
              <span data-type="caption" data-numeric="">
                {text.count(pack.stickerCount)} · {formatBytes(pack.totalSize, localeTag, messages.common.units)}
              </span>
              {installed !== undefined && (
                <span data-type="caption">
                  {update
                    ? text.updateAvailable(pack.version)
                    : text.installed(installed.catalog?.version ?? pack.version)}
                </span>
              )}
            </div>
            <div className="hub-sticker-catalog-actions">
              {installed === undefined ? (
                <HubButton
                  type="button"
                  size="sm"
                  variant="primary"
                  disabled={busy !== null}
                  onClick={() => onAdd(pack)}
                >
                  <Download aria-hidden="true" size={14} /> {text.add}
                </HubButton>
              ) : (
                <>
                  {update && (
                    <HubButton
                      type="button"
                      size="sm"
                      variant="primary"
                      disabled={busy !== null}
                      onClick={() => onUpdate(pack)}
                    >
                      <RefreshCw aria-hidden="true" size={14} /> {text.update}
                    </HubButton>
                  )}
                  <HubIconButton
                    label={`${text.remove}: ${catalogTitle(pack)}`}
                    size="sm"
                    tone="danger"
                    disabled={busy !== null}
                    icon={<Trash2 aria-hidden="true" />}
                    onClick={() => onRemove(pack)}
                  />
                </>
              )}
            </div>
          </li>
        );
      })}
    </ul>
  );
}

/** One remote cover, loaded when its row approaches the viewport. */
function CatalogCover({ pack }: { pack: StickerCatalogPack }) {
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const [sentinel, near] = useNearView<HTMLSpanElement>();
  useEffect(() => {
    if (!near) return undefined;
    let live = true;
    let created: string | null = null;
    stickerCatalogCover(pack.id)
      .then((bytes) => {
        if (!live) return;
        const loaded = stickerSource(bytes);
        created = loaded.url;
        setPicture(loaded);
      })
      .catch(() => undefined);
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
  }, [pack.id, near]);
  return (
    <span ref={sentinel} className="hub-sticker-catalog-cover" aria-hidden="true">
      {picture === null ? null : <StickerImage source={picture} alt="" />}
    </span>
  );
}

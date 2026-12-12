import { ArrowDown, ArrowUp, Plus, Sparkles, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { AddStickerDialog } from "../expressions/AddStickerDialog";
import { ImportPackDialog } from "../expressions/ImportPackDialog";
import { MakePackDialog } from "../expressions/MakePackDialog";
import {
  packDisplayTitle,
  packStickers,
  usePersonalStickers,
  type PersonalPack,
  type PersonalSticker,
} from "../expressions/personalStickerStore";
import { StickerCatalogDialog } from "../expressions/StickerCatalogDialog";
import { StickerGuideButton } from "../expressions/StickerGuideButton";
import { useStickerCatalogSettings } from "../expressions/stickerCatalogSettings";
import { StickerImage } from "../expressions/StickerImage";
import { useStickerSource } from "../expressions/StickerTab";
import { SettingsGroup, SettingsPage } from "./SettingsPage";
import "../expressions/expressions.css";

/**
 * Settings → Stickers: the person's own packs. Add a sticker, import a pack
 * from a link, make a pack, and per pack rename, reorder, make public or
 * private, delete (through the danger confirmation) and remove single
 * stickers. Built-in packs are listed in the picker and credited in About.
 */
export function SettingsStickersSection() {
  const { messages } = useI18n();
  const text = messages.expressions;
  const document = usePersonalStickers((state) => state.document);
  const autoUpdate = useStickerCatalogSettings((state) => state.preferences.autoUpdate);
  const [adding, setAdding] = useState<{ packId?: string } | null>(null);
  const [importing, setImporting] = useState<"link" | "file" | null>(null);
  const [cataloging, setCataloging] = useState(false);
  const [making, setMaking] = useState(false);
  useEffect(() => {
    usePersonalStickers.getState().reload();
    useStickerCatalogSettings.getState().reload();
  }, []);
  return (
    <SettingsPage
      titleId="settings-stickers-title"
      title={messages.settings.sectionStickers}
      actions={
        <>
          <HubButton type="button" variant="secondary" size="sm" onClick={() => setAdding({})}>
            <Plus aria-hidden="true" size={14} /> {text.sticker.add}
          </HubButton>
          <HubButton type="button" variant="ghost" size="sm" onClick={() => setMaking(true)}>
            <Sparkles aria-hidden="true" size={14} /> {text.maker.open}
          </HubButton>
          <HubButton type="button" variant="ghost" size="sm" onClick={() => setCataloging(true)}>
            {text.catalog.open}
          </HubButton>
          <HubButton type="button" variant="ghost" size="sm" onClick={() => setImporting("file")}>
            {text.importFile.open}
          </HubButton>
          <HubButton type="button" variant="ghost" size="sm" onClick={() => setImporting("link")}>
            {text.importLink.open}
          </HubButton>
          <HubButton
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => usePersonalStickers.getState().createPack(text.packs.create)}
          >
            {text.packs.create}
          </HubButton>
          <StickerGuideButton />
        </>
      }
    >
      <SettingsGroup>
        <HubSwitch
          checked={autoUpdate}
          onCheckedChange={(value) => useStickerCatalogSettings.getState().setAutoUpdate(value)}
          label={text.catalog.autoUpdate}
          description={text.catalog.autoUpdateHint}
        />
      </SettingsGroup>
      {document.packs.length === 0 && (
        <SettingsGroup>
          <p data-type="body" className="hub-sticker-settings-empty">{text.packs.empty}</p>
        </SettingsGroup>
      )}
      {document.packs.map((pack, index) => (
        pack.catalog !== undefined ? (
          <CatalogPackGroup key={pack.id} pack={pack} stickers={packStickers(document, pack)} />
        ) : (
          <PackGroup
            key={pack.id}
            pack={pack}
            stickers={packStickers(document, pack)}
            first={index === 0}
            last={index === document.packs.length - 1}
            onAdd={() => setAdding({ packId: pack.id })}
          />
        )
      ))}
      {adding !== null && (
        <AddStickerDialog
          open
          onClose={() => setAdding(null)}
          initialPackId={adding.packId}
          onBrowsePacks={() => {
            setAdding(null);
            setCataloging(true);
          }}
        />
      )}
      {importing !== null && <ImportPackDialog open from={importing} onClose={() => setImporting(null)} />}
      {making && <MakePackDialog open onClose={() => setMaking(false)} />}
      {cataloging && <StickerCatalogDialog open onClose={() => setCataloging(false)} />}
    </SettingsPage>
  );
}

/** One downloaded catalog pack: its signed credit, its stickers and Remove. Update lives in the catalog list. */
function CatalogPackGroup({ pack, stickers }: { pack: PersonalPack; stickers: PersonalSticker[] }) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const confirm = useConfirm();
  const name = packDisplayTitle(pack, locale, text.packs.defaultTitle);
  return (
    <SettingsGroup title={name}>
      {pack.catalog !== undefined && (
        <p data-type="caption" className="hub-sticker-catalog-credit">
          {text.catalog.byline(pack.catalog.author, pack.catalog.license)} · {text.catalog.installed(pack.catalog.version)}
        </p>
      )}
      <div className="hub-expression-sticker-grid">
        {stickers.map((sticker) => (
          <CatalogPackSticker key={sticker.id} sticker={sticker} />
        ))}
      </div>
      <HubButton
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => {
          void confirm({
            title: text.catalog.removeConfirmTitle(name),
            description: text.catalog.removeConfirmBody,
            confirmLabel: text.catalog.remove,
            tone: "danger",
          }).then((answer) => {
            if (answer.status === "confirmed") usePersonalStickers.getState().deletePack(pack.id);
          });
        }}
      >
        {text.catalog.remove}
      </HubButton>
    </SettingsGroup>
  );
}

function CatalogPackSticker({ sticker }: { sticker: PersonalSticker }) {
  const { messages } = useI18n();
  const { picture, sentinel, failed, retry } = useStickerSource({ kind: "personal", stickerId: sticker.id });
  return (
    <div className="hub-expression-sticker-entry">
      <div ref={sentinel} className="hub-expression-sticker-tile">
        {failed ? (
          <button type="button" className="hub-expression-sticker-pick" onClick={retry}>{messages.common.retry}</button>
        ) : (
          <div className="hub-expression-sticker-pick">
            {picture === null ? messages.common.loading : <StickerImage source={picture} alt={sticker.title} />}
          </div>
        )}
      </div>
    </div>
  );
}

function PackGroup({
  pack,
  stickers,
  first,
  last,
  onAdd,
}: {
  pack: PersonalPack;
  stickers: PersonalSticker[];
  first: boolean;
  last: boolean;
  onAdd(): void;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const confirm = useConfirm();
  const store = usePersonalStickers.getState;
  const name = packDisplayTitle(pack, locale, text.packs.defaultTitle);
  return (
    <SettingsGroup title={name}>
      <div className="hub-sticker-settings-pack">
        <HubTextField
          aria-label={text.packs.name}
          placeholder={text.packs.defaultTitle}
          value={pack.title}
          onChange={(event) => store().renamePack(pack.id, event.target.value)}
        />
        <div className="hub-sticker-settings-actions">
          <HubIconButton
            label={text.packs.moveUp}
            icon={<ArrowUp />}
            disabled={first}
            onClick={() => store().movePack(pack.id, -1)}
          />
          <HubIconButton
            label={text.packs.moveDown}
            icon={<ArrowDown />}
            disabled={last}
            onClick={() => store().movePack(pack.id, 1)}
          />
          <HubIconButton
            label={text.packs.delete}
            tone="danger"
            icon={<Trash2 />}
            onClick={() => {
              void confirm({
                title: text.packs.deleteConfirm,
                description: text.packs.deleteBody,
                confirmLabel: text.packs.delete,
                tone: "danger",
              }).then((answer) => {
                if (answer.status === "confirmed") store().deletePack(pack.id);
              });
            }}
          />
        </div>
      </div>
      <HubSwitch
        checked={pack.public}
        onCheckedChange={(value) => store().setPackPublic(pack.id, value)}
        label={text.packs.public}
        description={text.packs.publicHint}
      />
      <div className="hub-expression-sticker-grid">
        {stickers.map((sticker) => (
          <PackSticker key={sticker.id} packId={pack.id} sticker={sticker} />
        ))}
        <button type="button" className="hub-expression-sticker-pick" aria-label={text.sticker.add} onClick={onAdd}>
          <Plus aria-hidden="true" />
        </button>
      </div>
    </SettingsGroup>
  );
}

function PackSticker({ packId, sticker }: { packId: string; sticker: PersonalSticker }) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const { picture, sentinel, failed, retry } = useStickerSource({ kind: "personal", stickerId: sticker.id });
  return (
    <div className="hub-expression-sticker-entry">
      <div ref={sentinel} className="hub-expression-sticker-tile">
        {failed ? (
          <button type="button" className="hub-expression-sticker-pick" onClick={retry}>{messages.common.retry}</button>
        ) : (
          <div className="hub-expression-sticker-pick">
            {picture === null ? messages.common.loading : <StickerImage source={picture} alt={sticker.title} />}
          </div>
        )}
        <button
          type="button"
          className="hub-expression-sticker-remove"
          aria-label={`${text.packs.removeSticker}: ${sticker.title}`}
          onClick={() => usePersonalStickers.getState().removeFromPack(packId, sticker.id)}
        >
          ×
        </button>
      </div>
      {/* Review M10: the name every send carries is the person's own, empty by default. */}
      <HubTextField
        size="sm"
        aria-label={text.sticker.name}
        placeholder={text.sticker.name}
        value={sticker.title}
        onChange={(event) => usePersonalStickers.getState().rename(sticker.id, event.target.value)}
      />
    </div>
  );
}

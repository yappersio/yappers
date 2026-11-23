/**
 * The `gallery-overlays` page (hub-rebuild-plan.md 6.3): menus, select,
 * combobox, tooltip, popover, hover card, dialog, confirmation and toasts,
 * open in the current look. P1C owns and fills it; P1B's gallery page
 * (`PrimitiveFixture`) renders it for the `gallery-overlays` scenario.
 *
 * The first part shows every overlay open as a static specimen (the
 * components' `portal={false}`: in place, not positioned, not registered),
 * so one screenshot per look reviews them all; three persistent toasts sit
 * in the live toast viewport. The second part holds live triggers for the
 * keyboard, browser-key and motion checks, with their own confirmation and
 * toast hosts and live region (a gallery page has no Utility Layer and no
 * LayerProvider). Gallery copy is test fixture text in both locales; shared
 * strings come from the catalogs.
 */

import { Bell, Copy, FolderInput, Link2, MoreHorizontal, Search, Trash2, UserPlus } from "lucide-react";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useI18n } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/types";
import { installBrowserGuard } from "../../shared/ui/overlay/browserGuard";
import { ConfirmHost } from "../../shared/ui/overlay/ConfirmHost";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubHoverCard } from "../../shared/ui/overlay/HubHoverCard";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import { HubScrollArea } from "../../shared/ui/overlay/HubScrollArea";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubSheet } from "../../shared/ui/overlay/HubSheet";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
import { ToastHost } from "../../shared/ui/overlay/ToastHost";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubLiveRegion } from "../../shared/ui/primitive/HubLiveRegion";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubContextMenu, HubMenu, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

const COPY = {
  en: {
    title: "Overlays and services",
    lead: "Every overlay open, then the live controls.",
    live: "Live",
    menu: "Menu",
    contextMenu: "Text editing menu",
    select: "Select",
    selectStale: "Select, value gone",
    combobox: "Combobox",
    tooltip: "Tooltips",
    popover: "Popover",
    hoverCard: "Hover card",
    dialog: "Dialog",
    confirm: "Confirmation",
    sheet: "Docked sheet",
    scroll: "Scroll area, Tier B",
    channelActions: "Channel actions",
    copyLink: "Copy link",
    rename: "Rename channel",
    renameHint: "Everyone in the Space sees the new name",
    mute: "Mute notifications",
    sort: "Sort",
    newest: "Newest first",
    oldest: "Oldest first",
    moveTo: "Move to category",
    general: "General",
    projects: "Projects",
    deleteChannel: "Delete channel",
    look: "Look",
    pickLook: "Pick a look",
    byDay: "By day",
    atNight: "At night",
    microphone: "Microphone",
    usbMic: "USB microphone",
    notConnected: "Not connected",
    search: "Search everything",
    searchDescription: "Channels, people and messages on this device",
    invite: "Invite people",
    inviteDescription: "Anyone with the link can ask to join.",
    inviteLink: "hub://join/tokyo-trip",
    person: "Aiko Tanaka",
    personStatus: "Online, planning the Tokyo trip",
    renameGroup: "Rename group",
    renameGroupDescription: "Only you see this name.",
    groupName: "Group name",
    nameTaken: "That name is already used on this device.",
    deleteMessage: "Delete this message?",
    deleteMessageDescription: "It disappears for everyone in #general.",
    deleteMessageAction: "Delete message",
    members: "Members",
    membersDescription: "12 online",
    toastSendFailed: "Message not sent",
    toastSendFailedDetail: "Nobody in #general was reachable.",
    toastStorage: "Storage limited",
    toastStorageDetail: "Attachments are kept for 7 days.",
    toastSaved: "Profile saved",
    openDialog: "Open dialog",
    openConfirm: "Delete a message",
    openPrompt: "Rename canvas",
    openSheet: "Open Space settings",
    showToast: "Show a toast",
    canvasName: "Canvas name",
    nameRequired: "A name is required.",
    spaceSettings: "Space settings",
    spaceSettingsDescription: "Name, picture and join rules.",
    contextTarget: "Right-click or press Shift+F10 here",
    retry: "Retry",
  },
  tr: {
    title: "Katmanlar ve hizmetler",
    lead: "Her katman a\u00e7\u0131k, ard\u0131ndan canl\u0131 denetimler.",
    live: "Canl\u0131",
    menu: "Men\u00fc",
    contextMenu: "Metin d\u00fczenleme men\u00fcs\u00fc",
    select: "Se\u00e7im",
    selectStale: "Se\u00e7im, de\u011fer yok",
    combobox: "Birle\u015fik kutu",
    tooltip: "\u0130pu\u00e7lar\u0131",
    popover: "A\u00e7\u0131l\u0131r pencere",
    hoverCard: "\u00dczerine gelme kart\u0131",
    dialog: "\u0130leti\u015fim kutusu",
    confirm: "Onay",
    sheet: "Sabit yan panel",
    scroll: "Kayd\u0131rma alan\u0131, B katman\u0131",
    channelActions: "Kanal eylemleri",
    copyLink: "Ba\u011flant\u0131y\u0131 kopyala",
    rename: "Kanal\u0131 yeniden adland\u0131r",
    renameHint: "Alandaki herkes yeni ad\u0131 g\u00f6r\u00fcr",
    mute: "Bildirimleri sessize al",
    sort: "S\u0131rala",
    newest: "\u00d6nce en yeni",
    oldest: "\u00d6nce en eski",
    moveTo: "Kategoriye ta\u015f\u0131",
    general: "Genel",
    projects: "Projeler",
    deleteChannel: "Kanal\u0131 sil",
    look: "G\u00f6r\u00fcn\u00fcm",
    pickLook: "Bir g\u00f6r\u00fcn\u00fcm se\u00e7in",
    byDay: "G\u00fcnd\u00fcz",
    atNight: "Gece",
    microphone: "Mikrofon",
    usbMic: "USB mikrofon",
    notConnected: "Ba\u011fl\u0131 de\u011fil",
    search: "Her \u015feyde ara",
    searchDescription: "Bu cihazdaki kanallar, ki\u015filer ve mesajlar",
    invite: "Ki\u015fileri davet et",
    inviteDescription: "Ba\u011flant\u0131ya sahip olan herkes kat\u0131lmak i\u00e7in istekte bulunabilir.",
    inviteLink: "hub://join/tokyo-trip",
    person: "Aiko Tanaka",
    personStatus: "\u00c7evrimi\u00e7i, Tokyo gezisini planl\u0131yor",
    renameGroup: "Grubu yeniden adland\u0131r",
    renameGroupDescription: "Bu ad\u0131 yaln\u0131zca siz g\u00f6r\u00fcrs\u00fcn\u00fcz.",
    groupName: "Grup ad\u0131",
    nameTaken: "Bu ad bu cihazda zaten kullan\u0131l\u0131yor.",
    deleteMessage: "Bu mesaj silinsin mi?",
    deleteMessageDescription: "#genel kanal\u0131ndaki herkes i\u00e7in kaybolur.",
    deleteMessageAction: "Mesaj\u0131 sil",
    members: "\u00dcyeler",
    membersDescription: "12 \u00e7evrimi\u00e7i",
    toastSendFailed: "Mesaj g\u00f6nderilemedi",
    toastSendFailedDetail: "#genel kanal\u0131nda kimseye ula\u015f\u0131lamad\u0131.",
    toastStorage: "Depolama s\u0131n\u0131rl\u0131",
    toastStorageDetail: "Ekler 7 g\u00fcn saklan\u0131r.",
    toastSaved: "Profil kaydedildi",
    openDialog: "\u0130leti\u015fim kutusunu a\u00e7",
    openConfirm: "Bir mesaj\u0131 sil",
    openPrompt: "Tuvali yeniden adland\u0131r",
    openSheet: "Alan ayarlar\u0131n\u0131 a\u00e7",
    showToast: "Bildirim g\u00f6ster",
    canvasName: "Tuval ad\u0131",
    nameRequired: "Bir ad gerekli.",
    spaceSettings: "Alan ayarlar\u0131",
    spaceSettingsDescription: "Ad, resim ve kat\u0131lma kurallar\u0131.",
    contextTarget: "Burada sa\u011f t\u0131klay\u0131n veya Shift+F10 tu\u015flar\u0131na bas\u0131n",
    retry: "Tekrar dene",
  },
} as const;

type Copy = { [K in keyof (typeof COPY)["en"]]: string };

const COPY_BY_LOCALE: Record<Locale, Copy> = {
  en: COPY.en,
  tr: COPY.tr,
  de: COPY.en,
  es: COPY.en,
  fr: COPY.en,
  "pt-BR": COPY.en,
};

/** The nine looks, each option's swatch painted with that look's own accent token. */
const LOOKS: readonly { value: string; label: string; night: boolean }[] = [
  { value: "sky-light", label: "Open Sky", night: false },
  { value: "lens-light", label: "Aperture", night: false },
  { value: "pixel-light", label: "Pixel City", night: false },
  { value: "sky-dark", label: "Open Sky \u00b7 Dusk", night: true },
  { value: "night-dark", label: "Night Transit", night: true },
  { value: "lens-dark", label: "Aperture \u00b7 Graphite", night: true },
  { value: "horizon-dark", label: "Horizon", night: true },
  { value: "pixel-dark", label: "Pixel City \u00b7 Night", night: true },
  { value: "relay-dark", label: "Relay", night: true },
];

const page: CSSProperties = {
  display: "grid",
  gap: "var(--hub-space-4)",
  padding: "var(--hub-space-5)",
  color: "var(--hub-text-body)",
};

const grid: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fill, minmax(300px, 1fr))",
  alignItems: "start",
  gap: "var(--hub-space-4)",
};

const cell: CSSProperties = {
  display: "grid",
  alignContent: "start",
  gap: "var(--hub-space-3)",
  minWidth: 0,
  padding: "var(--hub-space-4)",
  borderRadius: "var(--hub-radius-lg)",
  background: "var(--hub-surface-reading-solid)",
  boxShadow: "var(--hub-shadow-raised)",
};

const caption: CSSProperties = {
  color: "var(--hub-text-tertiary)",
  font: "var(--hub-type-section-label)",
  letterSpacing: "var(--hub-type-section-label-tracking)",
  textTransform: "var(--hub-type-section-label-case)" as CSSProperties["textTransform"],
};

const row: CSSProperties = { display: "flex", flexWrap: "wrap", alignItems: "center", gap: "var(--hub-space-2)" };

function Cell({ title, children, wide = false }: { title: string; children: ReactNode; wide?: boolean }) {
  return (
    <section style={{ ...cell, gridColumn: wide ? "span 2" : undefined }} aria-label={title}>
      <h2 style={caption}>{title}</h2>
      {children}
    </section>
  );
}

function Swatch({ look }: { look: string }) {
  return (
    <span
      className={`hub-look-${look}`}
      aria-hidden="true"
      style={{
        display: "block",
        width: "var(--hub-icon-md)",
        height: "var(--hub-icon-md)",
        borderRadius: "var(--hub-radius-avatar)",
        background: "var(--hub-accent)",
        boxShadow: "inset 0 0 0 1px var(--hub-line-default)",
      }}
    />
  );
}

function lookOptions(copy: Copy): SelectOption[] {
  return LOOKS.map((look) => ({
    value: look.value,
    label: look.label,
    group: look.night ? copy.atNight : copy.byDay,
    leading: <Swatch look={look.value} />,
  }));
}

function menuEntries(copy: Copy, onPick: (label: string) => void): HubMenuEntry[] {
  return [
    {
      kind: "group",
      id: "share",
      items: [
        { id: "copy", label: copy.copyLink, icon: <Link2 size={16} />, shortcut: ["Ctrl", "L"], onSelect: () => onPick(copy.copyLink) },
        {
          id: "rename",
          label: copy.rename,
          description: copy.renameHint,
          icon: <Copy size={16} />,
          onSelect: () => onPick(copy.rename),
        },
      ],
    },
    { kind: "checkbox", id: "mute", label: copy.mute, icon: <Bell size={16} />, checked: true, onCheckedChange: () => undefined },
    {
      kind: "radio-group",
      id: "sort",
      label: copy.sort,
      value: "newest",
      items: [
        { value: "newest", label: copy.newest },
        { value: "oldest", label: copy.oldest },
      ],
      onValueChange: () => undefined,
    },
    {
      kind: "submenu",
      id: "move",
      label: copy.moveTo,
      icon: <FolderInput size={16} />,
      items: [
        { id: "general", label: copy.general, onSelect: () => onPick(copy.general) },
        { id: "projects", label: copy.projects, onSelect: () => onPick(copy.projects) },
      ],
    },
    { kind: "separator", id: "danger" },
    { id: "delete", label: copy.deleteChannel, icon: <Trash2 size={16} />, tone: "danger", onSelect: () => onPick(copy.deleteChannel) },
  ];
}

export function OverlaysSection() {
  const { locale, messages } = useI18n();
  const copy = COPY_BY_LOCALE[locale];

  // A gallery page never runs mountDesktopApp: install the browser-surface
  // guard it would, with development keys, for the browser-key check.
  useEffect(() => installBrowserGuard(window, { production: false }), []);

  // Three persistent toasts in the live viewport, for the screenshot.
  useEffect(() => {
    const ids: ToastId[] = [
      toast.show({ tone: "positive", title: copy.toastSaved, duration: "persistent" }),
      toast.show({ tone: "warning", title: copy.toastStorage, description: copy.toastStorageDetail, duration: "persistent" }),
      toast.show({
        tone: "danger",
        title: copy.toastSendFailed,
        description: copy.toastSendFailedDetail,
        action: { label: copy.retry, onAction: () => undefined },
      }),
    ];
    return () => ids.forEach((id) => toast.dismiss(id));
  }, [copy]);

  return (
    <div style={page} data-testid="gallery-overlays">
      <header style={{ display: "grid", gap: "var(--hub-space-1)" }}>
        <h1 data-type="page-title">{copy.title}</h1>
        <p style={{ color: "var(--hub-text-secondary)" }}>{copy.lead}</p>
      </header>
      <div style={grid}>
        <Cell title={copy.menu}>
          <HubMenu label={copy.channelActions} items={menuEntries(copy, () => undefined)} portal={false} defaultOpen />
        </Cell>
        <Cell title={copy.contextMenu}>
          <HubMenu
            label={messages.common.textEditing.menuLabel}
            trigger={{ kind: "icon", icon: <MoreHorizontal size={16} />, size: "compact" }}
            portal={false}
            defaultOpen
            items={[
              { id: "undo", label: messages.common.textEditing.undo, shortcut: [messages.common.keys.ctrl, "Z"], disabled: true, onSelect: () => undefined },
              { id: "cut", label: messages.common.textEditing.cut, shortcut: [messages.common.keys.ctrl, "X"], onSelect: () => undefined },
              { id: "copy", label: messages.common.textEditing.copy, shortcut: [messages.common.keys.ctrl, "C"], onSelect: () => undefined },
              { id: "paste", label: messages.common.textEditing.paste, shortcut: [messages.common.keys.ctrl, "V"], onSelect: () => undefined },
              { id: "all", label: messages.common.textEditing.selectAll, shortcut: [messages.common.keys.ctrl, "A"], onSelect: () => undefined },
            ]}
          />
        </Cell>
        <Cell title={copy.select}>
          <HubSelect
            label={copy.look}
            value="night-dark"
            onValueChange={() => undefined}
            options={lookOptions(copy)}
            placeholder={copy.pickLook}
            portal={false}
            defaultOpen
          />
        </Cell>
        <Cell title={copy.selectStale}>
          <HubSelect
            label={copy.microphone}
            value="usb"
            onValueChange={() => undefined}
            options={[]}
            placeholder={copy.pickLook}
            stale={{ label: copy.usbMic, description: copy.notConnected }}
          />
          <HubSelect
            label={copy.look}
            value={null}
            onValueChange={() => undefined}
            options={[]}
            placeholder={copy.pickLook}
            loading
            loadingLabel={messages.common.loading}
            portal={false}
            defaultOpen
          />
        </Cell>
        <Cell title={copy.combobox}>
          <HubCombobox
            options={messages.onboarding.profileStatusTemplates}
            defaultValue={messages.onboarding.profileStatusTemplates[0]?.slice(0, 3) ?? ""}
            triggerLabel={messages.onboarding.profileStatusOptions}
            suggestedLabel={messages.onboarding.profileStatusSuggested}
            customLabel={messages.onboarding.profileStatusCustom}
            clearValueLabel={messages.onboarding.profileStatusClear}
            useCustomLabel={messages.onboarding.profileStatusUseCustom}
            optionCountLabel={messages.onboarding.profileStatusOptionCount}
            aria-label={messages.onboarding.profileStatusOptions}
            portal={false}
            defaultOpen
          />
        </Cell>
        <Cell title={copy.tooltip}>
          <div style={{ ...row, paddingTop: "var(--hub-space-10)", gap: "var(--hub-space-8)" }}>
            <HubTooltip content={copy.search} shortcut={["Ctrl", "K"]} portal={false} defaultOpen>
              <HubIconButton type="button" label={copy.search}>
                <Search size={18} />
              </HubIconButton>
            </HubTooltip>
          </div>
          <HubTooltip kind="description" content={copy.searchDescription} portal={false} defaultOpen>
            <span>{copy.search}</span>
          </HubTooltip>
        </Cell>
        <Cell title={copy.popover}>
          <HubPopover
            label={copy.invite}
            title={copy.invite}
            description={copy.inviteDescription}
            closeLabel={messages.common.close}
            size="sm"
            trigger={{ render: (props) => <button {...props} aria-label={copy.invite}><UserPlus size={16} /></button> }}
            renderContent={() => <code data-selectable="">{copy.inviteLink}</code>}
            footer={
              <HubButton type="button" variant="primary" size="compact">
                {copy.copyLink}
              </HubButton>
            }
            portal={false}
            defaultOpen
          />
        </Cell>
        <Cell title={copy.hoverCard}>
          <HubHoverCard
            label={copy.person}
            size="sm"
            portal={false}
            defaultOpen
            content={
              <div style={{ display: "grid", gap: "var(--hub-space-1)" }}>
                <strong>{copy.person}</strong>
                <span style={{ color: "var(--hub-text-secondary)" }}>{copy.personStatus}</span>
              </div>
            }
          >
            <button type="button">{copy.person}</button>
          </HubHoverCard>
        </Cell>
        <Cell title={copy.dialog} wide>
          <HubDialog
            open
            portal={false}
            onClose={() => undefined}
            title={copy.renameGroup}
            description={copy.renameGroupDescription}
            closeLabel={messages.common.close}
            feedback={null}
            footer={
              <>
                <div data-scope="dialog" data-part="footer-secondary"
                  className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
                >
                  <HubButton type="button" variant="secondary">
                    {messages.common.cancel}
                  </HubButton>
                </div>
                <HubButton type="button" variant="primary">
                  {messages.common.save}
                </HubButton>
              </>
            }
          >
            <HubField label={copy.groupName} error={copy.nameTaken} messageLines={2}>
              <HubTextField defaultValue={copy.projects} />
            </HubField>
          </HubDialog>
        </Cell>
        <Cell title={copy.confirm}>
          <HubDialog
            open
            portal={false}
            role="alertdialog"
            size="sm"
            onClose={() => undefined}
            title={copy.deleteMessage}
            description={copy.deleteMessageDescription}
            closeLabel={messages.common.close}
            contentProps={{ "data-tone": "danger" }}
            feedback={null}
            footer={
              <>
                <div data-scope="dialog" data-part="footer-secondary"
                  className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
                >
                  <HubButton type="button" variant="secondary">
                    {messages.common.cancel}
                  </HubButton>
                </div>
                <HubButton type="button" variant="danger">
                  {copy.deleteMessageAction}
                </HubButton>
              </>
            }
          />
        </Cell>
        <Cell title={copy.sheet}>
          <div style={{ height: 220 }}>
            <HubSheet
              presentation="docked"
              open
              onClose={() => undefined}
              title={copy.members}
              description={copy.membersDescription}
              closeLabel={messages.common.close}
              resizable
              resizeLabel={messages.common.resizePanel}
              id="gallery-members"
            >
              <MemberRows count={6} />
            </HubSheet>
          </div>
        </Cell>
        <Cell title={copy.scroll}>
          <div style={{ display: "grid", height: 220 }}>
            <HubScrollArea tier="b" label={copy.members} edges>
              <MemberRows count={30} />
            </HubScrollArea>
          </div>
        </Cell>
      </div>
      <LiveControls copy={copy} />
    </div>
  );
}

function MemberRows({ count }: { count: number }) {
  const names = ["Aiko", "Elif", "Mert", "Sora", "Deniz", "Kenji", "\u0130pek", "Yuki", "Can", "Hana"];
  return (
    <ul style={{ display: "grid", gap: "var(--hub-space-1)", padding: "var(--hub-space-2) var(--hub-space-4)" }}>
      {Array.from({ length: count }, (_, index) => (
        <li key={index} style={{ minHeight: "var(--hub-layout-row-h)", display: "flex", alignItems: "center" }}>
          {names[index % names.length]} {index + 1}
        </li>
      ))}
    </ul>
  );
}

/**
 * Development hooks for the motion checks (`motion.mjs`: dialog-open,
 * menu-open, toast-deck, sheet-open). Each resolves once the surface's
 * enter or exit animations have finished.
 */
export interface OverlayMotionHooks {
  openDialog(): Promise<void>;
  closeDialog(): Promise<void>;
  openMenu(): Promise<void>;
  closeMenu(): Promise<void>;
  showToasts(count: number): Promise<void>;
  openSheet(): Promise<void>;
  closeSheet(): Promise<void>;
}

declare global {
  interface Window {
    __HUB_OVERLAYS__?: OverlayMotionHooks;
  }
}

/** The live surfaces: in a layer root, never the static specimens in the page. */
const IN_LAYER = '[data-hub-layer-root]:not([data-hub-layer-root="app"])';
const LIVE = {
  dialog: `${IN_LAYER} [data-scope="dialog"][data-part="content"]`,
  menu: `${IN_LAYER} [data-scope="menu"][data-part="content"]`,
  sheet: `${IN_LAYER} [data-scope="sheet"][data-part="content"]`,
  toast: `${IN_LAYER} [data-scope="toast"][data-part="root"]`,
};

/** Resolves when `ready()` holds (checked on DOM mutations, no polling), then when every animation under the matches ends. */
function whenSettled(selector: string, ready: (matches: Element[]) => boolean): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      const matches = [...document.querySelectorAll(selector)];
      if (!ready(matches)) return false;
      observer.disconnect();
      const animations = matches.flatMap((element) => element.getAnimations({ subtree: true }));
      void Promise.allSettled(animations.map((animation) => animation.finished)).then(() => resolve());
      return true;
    };
    const observer = new MutationObserver(() => void check());
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-status"] });
    check();
  });
}

const opened = (count = 1) => (matches: Element[]) =>
  matches.length >= count && matches.every((element) => element.getAttribute("data-status") === "open");
const gone = (matches: Element[]) => matches.length === 0;

/** The live dialog and sheet register how to open them, for the motion hooks. */
const livePanels: { dialog: ((open: boolean) => void) | null; sheet: ((open: boolean) => void) | null } = {
  dialog: null,
  sheet: null,
};

function LiveControls({ copy }: { copy: Copy }) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const [look, setLook] = useState<string | null>("sky-light");
  const liveRef = useRef<HTMLElement | null>(null);
  const announceRoot = useLayerRoot("announce");

  useEffect(() => {
    if (!import.meta.env.DEV) return;
    const menuTrigger = () => liveRef.current?.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]');
    window.__HUB_OVERLAYS__ = {
      openDialog: () => {
        livePanels.dialog?.(true);
        return whenSettled(LIVE.dialog, opened());
      },
      closeDialog: () => {
        livePanels.dialog?.(false);
        return whenSettled(LIVE.dialog, gone);
      },
      openMenu: () => {
        if (menuTrigger()?.getAttribute("aria-expanded") !== "true") menuTrigger()?.click();
        return whenSettled(LIVE.menu, opened());
      },
      closeMenu: () => {
        if (menuTrigger()?.getAttribute("aria-expanded") === "true") menuTrigger()?.click();
        return whenSettled(LIVE.menu, gone);
      },
      showToasts: (count) => {
        const ids = Array.from({ length: count }, (_, index) =>
          toast.show({ tone: "info", title: `${copy.toastSaved} ${index + 1}`, duration: "persistent" }),
        );
        // The newest three show; wait for their entrances.
        const shown = ids.slice(-3).map((id) => `${IN_LAYER} [aria-labelledby="${id}-title"]`);
        return whenSettled(shown.join(", "), opened(shown.length));
      },
      openSheet: () => {
        livePanels.sheet?.(true);
        return whenSettled(LIVE.sheet, opened());
      },
      closeSheet: () => {
        livePanels.sheet?.(false);
        return whenSettled(LIVE.sheet, gone);
      },
    };
    return () => {
      delete window.__HUB_OVERLAYS__;
    };
  }, [copy]);

  return (
    <section ref={liveRef} style={{ ...cell, gap: "var(--hub-space-4)" }} aria-label={copy.live}>
      <h2 style={caption}>{copy.live}</h2>
      <div style={row}>
        <HubMenu
          label={copy.channelActions}
          trigger={{ kind: "icon", icon: <MoreHorizontal size={16} /> }}
          items={menuEntries(copy, (label) => toast.show({ tone: "info", title: label }))}
        />
        <div style={{ width: 240 }}>
          <HubSelect
            label={copy.look}
            labelVisibility="hidden"
            value={look}
            onValueChange={setLook}
            options={lookOptions(copy)}
            placeholder={copy.pickLook}
          />
        </div>
        <div style={{ width: 240 }}>
          <HubCombobox
            options={messages.onboarding.profileStatusTemplates}
            triggerLabel={messages.onboarding.profileStatusOptions}
            suggestedLabel={messages.onboarding.profileStatusSuggested}
            customLabel={messages.onboarding.profileStatusCustom}
            clearValueLabel={messages.onboarding.profileStatusClear}
            useCustomLabel={messages.onboarding.profileStatusUseCustom}
            optionCountLabel={messages.onboarding.profileStatusOptionCount}
            aria-label={messages.onboarding.profileStatusOptions}
          />
        </div>
        <HubTooltip content={copy.search} shortcut={["Ctrl", "K"]}>
          <HubIconButton type="button" label={copy.search}>
            <Search size={18} />
          </HubIconButton>
        </HubTooltip>
        <HubPopover
          label={copy.invite}
          title={copy.invite}
          description={copy.inviteDescription}
          closeLabel={messages.common.close}
          morphFrom
          trigger={{
            render: (props) => (
              <button {...props} className="hub-button hub-button-secondary hub-button-default">
                {copy.invite}
              </button>
            ),
          }}
          renderContent={() => <code data-selectable="">{copy.inviteLink}</code>}
        />
        <HubHoverCard
          label={copy.person}
          content={
            <div style={{ display: "grid", gap: "var(--hub-space-1)" }}>
              <strong>{copy.person}</strong>
              <span style={{ color: "var(--hub-text-secondary)" }}>{copy.personStatus}</span>
            </div>
          }
        >
          <button type="button">{copy.person}</button>
        </HubHoverCard>
      </div>
      <div style={row}>
        <DialogDemo copy={copy} />
        <HubButton
          type="button"
          data-gallery-open="confirm"
          onClick={(event) =>
            void confirm(
              {
                title: copy.deleteMessage,
                description: copy.deleteMessageDescription,
                confirmLabel: copy.deleteMessageAction,
                tone: "danger",
                allowShiftSkip: true,
              },
              { shiftKey: event.shiftKey },
            )
          }
        >
          {copy.openConfirm}
        </HubButton>
        <PromptDemo copy={copy} />
        <SheetDemo copy={copy} />
        <HubButton
          type="button"
          data-gallery-open="toast"
          onClick={() => toast.show({ tone: "info", title: copy.toastSaved, dedupeKey: "gallery" })}
        >
          {copy.showToast}
        </HubButton>
        <HubContextMenu label={copy.channelActions} items={menuEntries(copy, (label) => toast.show({ tone: "info", title: label }))}>
          <span style={{ padding: "var(--hub-space-2)" }}>{copy.contextTarget}</span>
        </HubContextMenu>
      </div>
      <ConfirmHost />
      <ToastHost />
      {announceRoot !== null && createPortal(<HubLiveRegion />, announceRoot)}
    </section>
  );
}

/** Each live panel keeps its own state, so opening it renders only its subtree (as the app's hosts do). */
function DialogDemo({ copy }: { copy: Copy }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const [groupName, setGroupName] = useState<string>(copy.projects);
  const [look, setLook] = useState<string | null>("sky-light");

  useEffect(() => {
    livePanels.dialog = setOpen;
    return () => {
      livePanels.dialog = null;
    };
  }, []);

  return (
    <>
      <HubButton type="button" onClick={() => setOpen(true)} data-gallery-open="dialog">
        {copy.openDialog}
      </HubButton>
      <HubFormDialog
        open={open}
        onClose={() => setOpen(false)}
        title={copy.renameGroup}
        description={copy.renameGroupDescription}
        submitLabel={messages.common.save}
        dirty={groupName !== copy.projects}
        onSubmit={() => setOpen(false)}
      >
        <HubField label={copy.groupName} messageLines={2}>
          <HubTextField value={groupName} onChange={(event) => setGroupName(event.target.value)} />
        </HubField>
        <div style={{ width: 240 }}>
          <HubSelect label={copy.look} value={look} onValueChange={setLook} options={lookOptions(copy)} placeholder={copy.pickLook} />
        </div>
      </HubFormDialog>
    </>
  );
}

function PromptDemo({ copy }: { copy: Copy }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <>
      <HubButton type="button" onClick={() => setOpen(true)} data-gallery-open="prompt">
        {copy.openPrompt}
      </HubButton>
      <HubPromptDialog
        open={open}
        onClose={() => setOpen(false)}
        title={copy.openPrompt}
        fieldLabel={copy.canvasName}
        value={copy.projects}
        submitLabel={messages.common.save}
        validate={(value) => (value.trim() === "" ? copy.nameRequired : null)}
        onSubmit={() => setOpen(false)}
      />
    </>
  );
}

function SheetDemo({ copy }: { copy: Copy }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);

  useEffect(() => {
    livePanels.sheet = setOpen;
    return () => {
      livePanels.sheet = null;
    };
  }, []);

  return (
    <>
      <HubButton type="button" onClick={() => setOpen(true)} data-gallery-open="sheet">
        {copy.openSheet}
      </HubButton>
      <HubSheet
        presentation="overlay"
        open={open}
        onClose={() => setOpen(false)}
        title={copy.spaceSettings}
        description={copy.spaceSettingsDescription}
        closeLabel={messages.common.close}
        width={480}
      >
        <MemberRows count={12} />
      </HubSheet>
    </>
  );
}

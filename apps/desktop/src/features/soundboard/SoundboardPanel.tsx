// The soundboard panel (design 2026-11-18 soundboard.md 6.2, pads 2026-12-14): the call bar's
// popover on a desktop, its bottom sheet on a phone, and the voice panel's popover. The pack tabs
// (This Space or This group in a Space or group call, Default, Favourites) sit above a bank of
// square pads four across, a search field above it past twelve sounds, and under it the master
// mute, the volume, Manage sounds for a `manage_sounds` holder and the credits menu. The bank is
// always a whole rectangle: empty pads fill the last row, and a manager's own pack fills a 4 x 4
// bank whose empty pads add a sound. One tab stop: arrows move through the pads, Enter or Space
// plays, P previews, F stars, M mutes the whole soundboard. A touch held on a pad previews it.

import { AudioLines, Ban, Clock3, Download, Headphones, Info, MoreHorizontal, Plus, Square, Star, Volume2, VolumeX } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

import {
  MAX_SOUNDBOARD_GAIN_PERCENT,
  PERSONAL_SOUND_LIBRARY_MAX,
  SPACE_SOUND_PACK_MAX,
} from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { VOLUME_STEP_PERCENT } from "../scopedSpaces/scopedVoicePeerVolumes";
import { DEFAULT_SOUND_PACK } from "./defaultPack";
import {
  defaultTiles,
  favouriteTiles,
  filterSoundTiles,
  PAD_BANK_ROWS,
  PAD_COLUMNS,
  padSlots,
  personalTiles,
  PHONE_PAD_COLUMNS,
  secondsLeft,
  soundboardTabs,
  soundGridMove,
  soundTilePlays,
  soundTileState,
  spaceTiles,
  timedMark,
  type PadSlot,
  type PersonalLibrary,
  type SoundboardTab,
  type SoundTile,
  type SoundTileState,
} from "./soundboardModel";
import {
  expireSoundboardTimers,
  loadDefaultPack,
  loadPersonalSounds,
  loadSpacePack,
  loadSpacePersonalSounds,
  soundboardStore,
  stopPreview,
  useSoundboardStore,
  type SoundboardLoad,
} from "./soundboardStore";
import {
  soundTileName,
  useSoundboardActions,
  useSoundPlace,
  type SoundboardAccess,
  type SoundboardActions,
  type SoundboardText,
} from "./useSoundboard";

/** How long a touch is held before it previews instead of playing. */
const LONG_PRESS_MS = 500;

/** The tab the panel last showed, so it opens there again while the app runs. */
let lastTab: SoundboardTab | null = null;

type Mark = { fromMs: number; untilMs: number };

export function SoundboardPanel({ access, mobile, onManage, onAdd, onAddPersonal, credits, onCredits }: {
  access: SoundboardAccess;
  mobile: boolean;
  /** Opens the Space's (the group's) Sounds settings; only for a `manage_sounds` holder. */
  onManage(): void;
  /** Opens the upload dialog for a new sound in the call's pack; only for a `manage_sounds` holder. */
  onAdd?(): void;
  /** Opens the upload dialog for a new sound in the account's own library ("My sounds"). */
  onAddPersonal?(): void;
  /** The credits show instead of the pads (the header's menu opens them). */
  credits: boolean;
  onCredits(open: boolean): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.voice.soundboard;
  const actions = useSoundboardActions();
  const spaceId = access.scope.kind === "space" ? access.scope.spaceId : null;
  const place = useSoundPlace(spaceId);
  const settings = useSoundboardStore((state) => state.settings);
  const favourites = useSoundboardStore((state) => state.favourites);
  const defaultPack = useSoundboardStore((state) => state.defaultPack);
  const spacePacks = useSoundboardStore((state) => state.spacePacks);
  const fetching = useSoundboardStore((state) => state.fetching);
  const playing = useSoundboardStore((state) => state.playing);
  const cooldown = useSoundboardStore((state) => state.cooldown);
  const previewing = useSoundboardStore((state) => state.previewing);
  const personal = useSoundboardStore((state) => state.personal);
  const ownerAccountId = useSoundboardStore((state) => state.accountId);
  const tabs = soundboardTabs(access.scope);
  const [tab, setTab] = useState<SoundboardTab>(() => (lastTab !== null && tabs.includes(lastTab) ? lastTab : tabs[0]!));
  const [query, setQuery] = useState("");
  const columns = mobile ? PHONE_PAD_COLUMNS : PAD_COLUMNS;
  const now = useTicker(playing !== null || cooldown !== null || previewing !== null);

  // A preview stops when the panel closes (design 6.3).
  useEffect(() => () => {
    if (soundboardStore.getState().previewing !== null) void stopPreview();
  }, []);

  useEffect(() => {
    if (spaceId !== null) {
      void loadSpacePack(spaceId);
      // Whether this Space lets the library play here may have changed since the last read.
      void loadSpacePersonalSounds(spaceId);
    }
    const pack = soundboardStore.getState().defaultPack.status;
    if (pack !== "ready" && pack !== "loading") void loadDefaultPack();
    // The library may have changed on another of the account's devices: read it each time.
    void loadPersonalSounds();
  }, [spaceId]);

  useEffect(() => expireSoundboardTimers(now), [now]);

  const packSounds = useMemo(() => {
    const sounds: Record<string, NonNullable<(typeof spacePacks)[string]>["sounds"]> = {};
    for (const [id, entry] of Object.entries(spacePacks)) if (entry.status !== "idle") sounds[id] = entry.sounds;
    return sounds;
  }, [spacePacks]);
  const spaceEntry = spaceId === null ? undefined : spacePacks[spaceId];
  const library: PersonalLibrary = useMemo(
    () => ({ ownerAccountId, sounds: personal.sounds, allowed: access.personalAllowed }),
    [access.personalAllowed, ownerAccountId, personal.sounds],
  );
  const tiles: Record<SoundboardTab, SoundTile[]> = useMemo(() => ({
    space: spaceId === null ? [] : spaceTiles(spaceId, spaceEntry?.sounds ?? [], favourites),
    personal: personalTiles(library, favourites),
    default: defaultTiles(defaultPack.sounds, favourites),
    favourites: favouriteTiles(access.scope, favourites, defaultPack.sounds, packSounds, library),
  }), [access.scope, defaultPack.sounds, favourites, library, packSounds, spaceEntry, spaceId]);
  const loads: Record<SoundboardTab, SoundboardLoad> = {
    space: spaceEntry?.status ?? "loading",
    personal: personal.status,
    default: defaultPack.status,
    favourites: defaultPack.status,
  };
  const playMark = playing !== null && playing.untilMs > now ? playing : null;
  const coolMark = cooldown !== null && cooldown.untilMs > now ? cooldown : null;
  const live = {
    fetching,
    playingKey: playMark?.key ?? null,
    coolingDown: coolMark !== null,
    previewingKey: previewing !== null && previewing.untilMs > now ? previewing.key : null,
  };
  const waitSeconds = cooldown === null ? 0 : secondsLeft(cooldown.untilMs, now);
  // Adding needs the pack read, room in it, and the upload dialog's opener.
  const canAdd = access.manage && onAdd !== undefined && spaceEntry?.status === "ready";

  // The library always takes more while it has room; a Space that turned personal sounds off
  // still lets its owner fill the library, just not play it here.
  const canAddPersonal = onAddPersonal !== undefined && personal.status === "ready";

  const retry = (which: SoundboardTab) => () => {
    if (which === "space" && spaceId !== null) void loadSpacePack(spaceId);
    else if (which === "personal") void loadPersonalSounds();
    else void loadDefaultPack();
  };

  const label: Record<SoundboardTab, string> = {
    space: access.group ? text.tabGroup : text.tabSpace,
    personal: text.tabPersonal,
    default: text.tabDefault,
    favourites: text.tabFavourites,
  };

  /** Whose sounds each tab holds: the place's own pack is shared with everyone in it, the
   * library is the person's own and plays everywhere (unless this Space turned it off). */
  const hint: Record<SoundboardTab, string> = {
    space: text.sharedIn(place.name),
    personal: access.personalAllowed ? text.personalHint : text.personalOff,
    default: text.defaultHint,
    favourites: text.favouritesHint,
  };

  function body(which: SoundboardTab): ReactNode {
    return (
      <div className="soundboard-tab">
        <p className="soundboard-tab-hint" dir="auto">{hint[which]}</p>
        {pack(which)}
      </div>
    );
  }

  function pack(which: SoundboardTab): ReactNode {
    const all = tiles[which];
    const load = loads[which];
    const adds = (which === "space" && canAdd) || (which === "personal" && canAddPersonal);
    const room = which === "personal" ? PERSONAL_SOUND_LIBRARY_MAX : SPACE_SOUND_PACK_MAX;
    if (all.length === 0 && (load === "loading" || load === "idle")) {
      return <HubLoading size="panel" label={messages.common.loading} />;
    }
    if (all.length === 0 && (load === "error" || which === "default")) {
      return <HubEmptyState size="inline" title={text.loadFailed}
        actions={<HubButton size="sm" variant="secondary" onClick={retry(which)}>{text.retry}</HubButton>} />;
    }
    if (all.length === 0 && !adds) {
      if (which === "favourites") {
        return <HubEmptyState size="inline" title={text.emptyFavourites} description={text.emptyFavouritesHint} />;
      }
      if (which === "personal") {
        return <HubEmptyState size="inline" title={text.emptyPersonal} description={text.emptyPersonalHint} />;
      }
      return <HubEmptyState size="inline" title={access.group ? text.emptyGroup : text.emptySpace}
        actions={access.manage ? <HubButton size="sm" variant="secondary" onClick={onManage}>{text.add}</HubButton> : undefined} />;
    }
    const searching = query.trim().length > 0;
    const shown = searching
      ? filterSoundTiles(all, query, (tile) => soundTileName(tile, text), localeTag)
      : all;
    const slots = padSlots(shown, columns, adds && !searching
      ? { minPads: columns * PAD_BANK_ROWS, addable: Math.max(0, room - all.length) }
      : {});
    return (
      <>
        {all.length > 0 && (
          <HubSearchField value={query} onValueChange={setQuery} label={text.search}
            placeholder={text.search} clearLabel={text.clearSearch} className="soundboard-search" />
        )}
        <div className="soundboard-scroll">
          {slots.length === 0
            ? <p className="soundboard-no-match">{text.noMatches}</p>
            : <PadGrid slots={slots} columns={columns} live={live} playMark={playMark} coolMark={coolMark}
                waitSeconds={waitSeconds} cooldownKey={cooldown?.key ?? null} text={text} actions={actions}
                addLabel={which === "personal" ? text.addToPersonal : text.addTo(place.name)}
                onAdd={which === "personal" ? onAddPersonal : onAdd} />}
        </div>
      </>
    );
  }

  function onPanelKey(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "m" && event.key !== "M") return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const target = event.target as HTMLElement;
    if (target.closest("input, textarea, [contenteditable='true']") !== null) return;
    event.preventDefault();
    actions.setMuted(!settings.muted);
  }

  return (
    <div className="soundboard-panel" data-mobile={mobile || undefined} data-muted={settings.muted || undefined}
      onKeyDown={onPanelKey} aria-keyshortcuts="M">
      <div className="soundboard-volume-row">
        <HubIconButton size="sm" label={settings.muted ? text.unmute : text.mute} pressed={settings.muted}
          icon={settings.muted ? <VolumeX size={16} /> : <Volume2 size={16} />}
          onClick={() => actions.setMuted(!settings.muted)} />
        <HubSlider className="soundboard-volume" label={text.volume} value={settings.gainPercent}
          min={0} max={MAX_SOUNDBOARD_GAIN_PERCENT} step={VOLUME_STEP_PERCENT} format={text.volumeValue}
          disabled={settings.muted}
          onValueChange={(value) => actions.setGain(value, false)}
          onValueCommit={(value) => actions.setGain(value, true)} />
      </div>
      {credits
        ? <SoundCredits text={text} onBack={() => onCredits(false)} />
        : <HubTabs label={text.packs} value={tab} closeLabel={() => ""}
            onValueChange={(value) => {
              lastTab = value as SoundboardTab;
              setTab(value as SoundboardTab);
            }}
            items={tabs.map((id) => ({
              id,
              label: label[id],
              icon: id === "favourites" ? <Star size={14} aria-hidden="true" /> : undefined,
              content: body(id),
            }))} />}
    </div>
  );
}

/**
 * The panel's header controls, beside its title and Close: Manage sounds for a `manage_sounds`
 * holder, and the menu with the credits.
 */
export function SoundboardHeaderActions({ access, onManage, onCredits }: {
  access: SoundboardAccess;
  onManage(): void;
  onCredits(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  return (
    <>
      {access.manage && (
        <HubButton size="sm" variant="link" onClick={onManage}>{text.manage}</HubButton>
      )}
      <HubMenu label={text.more}
        trigger={{ kind: "icon", icon: <MoreHorizontal size={16} aria-hidden="true" />, size: "sm" }}
        items={[{ id: "credits", label: text.credits, icon: <Info size={15} aria-hidden="true" />,
          onSelect: onCredits }]} />
    </>
  );
}

/** Re-renders a few times a second while a playing mark or a cooldown runs; the current time. */
function useTicker(running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return undefined;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, [running]);
  return now;
}

/** The bank itself, presentational: the pads in `slots` with their live states. */
export function PadGrid({ slots, columns = PAD_COLUMNS, live, playMark, coolMark, waitSeconds, cooldownKey, text, actions, addLabel, onAdd }: {
  slots: readonly PadSlot[];
  /** Pads across: four on a desktop, three on a phone. */
  columns?: number;
  live: {
    fetching: ReadonlySet<string>;
    playingKey: string | null;
    coolingDown: boolean;
    previewingKey: string | null;
  };
  playMark: Mark | null;
  coolMark: Mark | null;
  waitSeconds: number;
  cooldownKey: string | null;
  text: SoundboardText;
  actions: SoundboardActions;
  /** The add pads' name, saying where a new sound goes ("Add a sound to Tokyo Crew"). */
  addLabel?: string;
  onAdd?(): void;
}) {
  const [focus, setFocus] = useState(0);
  const grid = useRef<HTMLDivElement>(null);
  // Sounds come first, then the add pads: the focusable pads are the bank's leading run.
  const focusable = slots.filter((slot) => slot.kind !== "blank").length;
  const current = Math.min(focus, focusable - 1);

  function focusPad(index: number) {
    setFocus(index);
    grid.current?.querySelectorAll<HTMLButtonElement>("[data-soundboard-pad]")[index]?.focus();
  }

  /** Arrows, Home and End move through the pads; the pad's own keys come after. */
  function onKeyDown(event: KeyboardEvent<HTMLElement>, index: number, tile: SoundTile | null) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const next = soundGridMove(index, event.key, focusable, columns);
    if (next !== null) {
      event.preventDefault();
      focusPad(next);
      return;
    }
    if (tile === null) return;
    if (event.key === "p" || event.key === "P") {
      event.preventDefault();
      actions.preview(tile);
    } else if (event.key === "f" || event.key === "F") {
      event.preventDefault();
      if (tile.reachable) actions.toggleFavourite(tile.ref);
    }
  }

  return (
    <div ref={grid} className="soundboard-grid" role="group" aria-label={text.grid}
      data-cooling={live.coolingDown || undefined} style={{ "--pad-columns": columns } as CSSProperties}>
      {slots.map((slot, index) => {
        if (slot.kind === "blank") return <span key={slot.key} className="soundboard-pad" data-kind="blank" aria-hidden="true" />;
        if (slot.kind === "add") {
          return (
            <div key={slot.key} className="soundboard-pad" data-kind="add">
              <HubTooltip kind="label" content={addLabel ?? text.add}>
                <button type="button" data-soundboard-pad="" className="soundboard-pad-main"
                  tabIndex={index === current ? 0 : -1} aria-label={addLabel ?? text.add} aria-haspopup="dialog"
                  onFocus={() => setFocus(index)} onKeyDown={(event) => onKeyDown(event, index, null)}
                  onClick={onAdd}>
                  <span className="soundboard-pad-face" aria-hidden="true"><Plus size={22} /></span>
                </button>
              </HubTooltip>
            </div>
          );
        }
        const tile = slot.tile;
        const state = soundTileState(tile, live);
        return (
          <SoundPad key={slot.key} tile={tile} state={state}
            previewing={tile.key === live.previewingKey}
            mark={state === "playing" ? playMark : state === "cooldown" ? coolMark : null}
            focusable={index === current} wait={tile.key === cooldownKey ? waitSeconds : 0} text={text}
            actions={actions} onFocus={() => setFocus(index)}
            onKeyDown={(event) => onKeyDown(event, index, tile)} />
        );
      })}
    </div>
  );
}

function SoundPad({ tile, state, previewing, mark, focusable, wait, text, actions, onFocus, onKeyDown }: {
  tile: SoundTile;
  state: SoundTileState;
  /** This pad's preview plays now: its button stops it. */
  previewing: boolean;
  /** The play or the cooldown the pad's meter runs through, while one runs. */
  mark: Mark | null;
  focusable: boolean;
  /** The seconds left of the cooldown, on the pad that was refused. */
  wait: number;
  text: SoundboardText;
  actions: SoundboardActions;
  onFocus(): void;
  onKeyDown(event: KeyboardEvent<HTMLDivElement>): void;
}) {
  const name = soundTileName(tile, text);
  const held = useRef<{ timer: number; fired: boolean } | null>(null);
  /** Counts this pad's presses: each one lights the pad once. */
  const [hits, setHits] = useState(0);
  const plays = soundTilePlays(state) || state === "remote";
  const note = state === "unavailable" ? text.notEveryone
    : state === "comingSoon" ? text.comingSoon
      : state === "remote" ? text.notDownloaded
        : state === "playing" ? text.playing
          : state === "cooldown" && wait > 0 ? text.wait(wait)
            : undefined;

  function startHold(event: PointerEvent<HTMLButtonElement>) {
    if (event.pointerType !== "touch" || !tile.reachable) return;
    const timer = window.setTimeout(() => {
      if (held.current === null) return;
      held.current.fired = true;
      actions.preview(tile);
    }, LONG_PRESS_MS);
    held.current = { timer, fired: false };
  }

  /** The touch lifted: the click that follows plays, unless the hold already previewed. */
  function endHold() {
    if (held.current !== null) window.clearTimeout(held.current.timer);
  }

  /** The browser took the touch (a scroll): no click follows. */
  function dropHold() {
    endHold();
    held.current = null;
  }

  return (
    <div className="soundboard-pad" data-kind="sound" data-state={state} data-favourite={tile.favourite || undefined}
      data-wait={wait > 0 || undefined} onKeyDown={onKeyDown}>
      <button type="button" data-soundboard-pad="" className="soundboard-pad-main"
        tabIndex={focusable ? 0 : -1} aria-label={text.play(name)} aria-disabled={!plays || undefined}
        aria-keyshortcuts="P F" aria-busy={state === "downloading" || undefined}
        aria-description={note}
        onFocus={onFocus}
        onPointerDown={startHold} onPointerUp={endHold} onPointerLeave={endHold} onPointerCancel={dropHold}
        onContextMenu={(event) => { if (held.current !== null) event.preventDefault(); }}
        onClick={() => {
          const fired = held.current?.fired === true;
          held.current = null;
          if (fired || !plays) return;
          setHits((count) => count + 1);
          actions.press(tile);
        }}>
        <span className="soundboard-pad-face" aria-hidden="true">
          {tile.emoji ?? <AudioLines size={26} />}
        </span>
        <span className="soundboard-pad-name" dir="auto" data-user-text={tile.userName !== null ? "" : undefined}>
          {padName(name)}
        </span>
        <PadMark state={state} wait={wait} text={text} />
        {mark !== null && <PadMeter key={mark.fromMs} kind={state === "playing" ? "play" : "cool"} mark={mark} />}
        {hits > 0 && <span key={hits} className="soundboard-pad-flash" aria-hidden="true" />}
      </button>
      <button type="button" tabIndex={-1} className="soundboard-pad-star"
        aria-pressed={tile.favourite} disabled={!tile.reachable && !tile.favourite}
        aria-label={tile.favourite ? text.unfavourite(name) : text.favourite(name)}
        onClick={() => actions.toggleFavourite(tile.ref)}>
        <Star size={13} aria-hidden="true" />
      </button>
      <button type="button" tabIndex={-1} className="soundboard-pad-preview"
        disabled={!tile.reachable || !tile.shipped}
        aria-label={previewing ? text.stopPreview(name) : text.preview(name)} aria-pressed={previewing}
        onClick={() => (previewing ? void actions.stopPreview() : actions.preview(tile))}>
        {previewing ? <Square size={12} aria-hidden="true" /> : <Headphones size={13} aria-hidden="true" />}
      </button>
    </div>
  );
}

/**
 * A name as a pad prints it: its hyphens never break a line ("beni-sen-mi" stays one word), so
 * a long name wraps at its spaces, then anywhere, and ends in an ellipsis on its second line.
 */
export function padName(name: string): string {
  return name.replace(/-/gu, "\u2011");
}

/** The pad's state glyph at its top: nothing while it simply plays. */
function PadMark({ state, wait, text }: { state: SoundTileState; wait: number; text: SoundboardText }) {
  if (state === "downloading") {
    return <span className="soundboard-pad-mark"><HubLoading size="inline" label={text.downloading} /></span>;
  }
  if (state === "cooldown" && wait > 0) {
    return <span className="soundboard-pad-mark" data-wait="" aria-hidden="true">{text.wait(wait)}</span>;
  }
  const glyph = state === "remote" ? <Download size={12} />
    : state === "comingSoon" ? <Clock3 size={12} />
      : state === "unavailable" ? <Ban size={12} />
        : null;
  return glyph === null ? null : <span className="soundboard-pad-mark" aria-hidden="true">{glyph}</span>;
}

/**
 * The pad's meter through a play (a bar filling along its foot) or the cooldown (a veil
 * draining off it). It runs in CSS from where the mark stood when it mounted, so the panel's
 * ticker never restarts it; reduced motion holds it still.
 */
function PadMeter({ kind, mark }: { kind: "play" | "cool"; mark: Mark }) {
  const [style] = useState<CSSProperties | null>(() => {
    const timed = timedMark(mark, Date.now());
    return timed === null ? null : {
      "--pad-meter-length": `${timed.lengthMs}ms`,
      "--pad-meter-past": `${-timed.pastMs}ms`,
    } as CSSProperties;
  });
  if (style === null) return null;
  return <span className="soundboard-pad-meter" data-kind={kind} style={style} aria-hidden="true" />;
}

function SoundCredits({ text, onBack }: { text: SoundboardText; onBack(): void }) {
  return (
    <div className="soundboard-credits">
      <HubButton size="sm" variant="ghost" onClick={onBack} data-autofocus="">{text.backToSounds}</HubButton>
      <ul aria-label={text.credits}>
        {DEFAULT_SOUND_PACK.map((entry) => (
          <li key={entry.id}>
            <span className="soundboard-credit-emoji" aria-hidden="true">{entry.emoji}</span>
            <span className="soundboard-credit-name">{text.default[entry.key]}</span>
            <span className="soundboard-credit-line">{text.creditOriginal}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

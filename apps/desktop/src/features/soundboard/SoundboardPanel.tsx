// The soundboard panel (design 2026-11-18 soundboard.md 6.2): the call bar's popover on a
// desktop and its bottom sheet on a phone. A header with the master mute, the volume and, for a
// `manage_sounds` holder, Manage sounds; the pack tabs (This Space or This group in a Space or
// group call, Default, Favourites), a search field above twelve sounds, and the grid. One tab
// stop: arrows move through the tiles, Enter or Space plays, P previews, F stars, M mutes the
// whole soundboard. A touch held on a tile previews it; the headphones button does the same.

import { AudioLines, Download, Headphones, Info, MoreHorizontal, Square, Star, Volume2, VolumeX } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

import { MAX_SOUNDBOARD_GAIN_PERCENT } from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";
import { VOLUME_STEP_PERCENT } from "../scopedSpaces/scopedVoicePeerVolumes";
import { DEFAULT_SOUND_PACK, freesoundPage, type DefaultSoundManifestEntry } from "./defaultPack";
import {
  defaultTiles,
  favouriteTiles,
  filterSoundTiles,
  SEARCH_THRESHOLD,
  secondsLeft,
  soundboardTabs,
  soundGridMove,
  soundTilePlays,
  soundTileState,
  spaceTiles,
  type SoundboardTab,
  type SoundTile,
  type SoundTileState,
} from "./soundboardModel";
import {
  expireSoundboardTimers,
  loadDefaultPack,
  loadSpacePack,
  soundboardStore,
  stopPreview,
  useSoundboardStore,
  type SoundboardLoad,
} from "./soundboardStore";
import {
  soundTileName,
  useSoundboardActions,
  type SoundboardAccess,
  type SoundboardActions,
  type SoundboardText,
} from "./useSoundboard";

/** How long a touch is held before it previews instead of playing. */
const LONG_PRESS_MS = 500;

export function SoundboardPanel({ access, mobile, onManage }: {
  access: SoundboardAccess;
  mobile: boolean;
  /** Opens the Space's (the group's) Sounds settings; only for a `manage_sounds` holder. */
  onManage(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.voice.soundboard;
  const actions = useSoundboardActions();
  const spaceId = access.scope.kind === "space" ? access.scope.spaceId : null;
  const settings = useSoundboardStore((state) => state.settings);
  const favourites = useSoundboardStore((state) => state.favourites);
  const defaultPack = useSoundboardStore((state) => state.defaultPack);
  const spacePacks = useSoundboardStore((state) => state.spacePacks);
  const fetching = useSoundboardStore((state) => state.fetching);
  const playing = useSoundboardStore((state) => state.playing);
  const cooldown = useSoundboardStore((state) => state.cooldown);
  const previewing = useSoundboardStore((state) => state.previewing);
  const tabs = soundboardTabs(access.scope);
  const [tab, setTab] = useState<SoundboardTab>(tabs[0]!);
  const [query, setQuery] = useState("");
  const [credits, setCredits] = useState(false);
  const now = useTicker(playing !== null || cooldown !== null || previewing !== null);

  // A preview stops when the panel closes (design 6.3).
  useEffect(() => () => {
    if (soundboardStore.getState().previewing !== null) void stopPreview();
  }, []);

  useEffect(() => {
    if (spaceId !== null) void loadSpacePack(spaceId);
    const pack = soundboardStore.getState().defaultPack.status;
    if (pack !== "ready" && pack !== "loading") void loadDefaultPack();
  }, [spaceId]);

  useEffect(() => expireSoundboardTimers(now), [now]);

  const packSounds = useMemo(() => {
    const sounds: Record<string, NonNullable<(typeof spacePacks)[string]>["sounds"]> = {};
    for (const [id, entry] of Object.entries(spacePacks)) if (entry.status !== "idle") sounds[id] = entry.sounds;
    return sounds;
  }, [spacePacks]);
  const spaceEntry = spaceId === null ? undefined : spacePacks[spaceId];
  const tiles: Record<SoundboardTab, SoundTile[]> = useMemo(() => ({
    space: spaceId === null ? [] : spaceTiles(spaceId, spaceEntry?.sounds ?? [], favourites),
    default: defaultTiles(defaultPack.sounds, favourites),
    favourites: favouriteTiles(access.scope, favourites, defaultPack.sounds, packSounds),
  }), [access.scope, defaultPack.sounds, favourites, packSounds, spaceEntry, spaceId]);
  const loads: Record<SoundboardTab, SoundboardLoad> = {
    space: spaceEntry?.status ?? "loading",
    default: defaultPack.status,
    favourites: defaultPack.status,
  };
  const live = {
    fetching,
    playingKey: playing !== null && playing.untilMs > now ? playing.key : null,
    coolingDown: cooldown !== null && cooldown.untilMs > now,
    previewingKey: previewing !== null && previewing.untilMs > now ? previewing.key : null,
  };
  const waitSeconds = cooldown === null ? 0 : secondsLeft(cooldown.untilMs, now);

  const retry = (which: SoundboardTab) => () => {
    if (which === "space" && spaceId !== null) void loadSpacePack(spaceId);
    else void loadDefaultPack();
  };

  const label: Record<SoundboardTab, string> = {
    space: access.group ? text.tabGroup : text.tabSpace,
    default: text.tabDefault,
    favourites: text.tabFavourites,
  };

  function body(which: SoundboardTab): ReactNode {
    const all = tiles[which];
    const load = loads[which];
    if (all.length === 0 && (load === "loading" || load === "idle")) {
      return <HubLoading size="panel" label={messages.common.loading} />;
    }
    if (all.length === 0 && (load === "error" || which === "default")) {
      return <HubEmptyState size="inline" title={text.loadFailed}
        actions={<HubButton size="sm" variant="secondary" onClick={retry(which)}>{text.retry}</HubButton>} />;
    }
    if (all.length === 0) {
      if (which === "favourites") {
        return <HubEmptyState size="inline" title={text.emptyFavourites} description={text.emptyFavouritesHint} />;
      }
      return <HubEmptyState size="inline" title={access.group ? text.emptyGroup : text.emptySpace}
        actions={access.manage ? <HubButton size="sm" variant="secondary" onClick={onManage}>{text.add}</HubButton> : undefined} />;
    }
    const searchable = all.length > SEARCH_THRESHOLD;
    const shown = searchable
      ? filterSoundTiles(all, query, (tile) => soundTileName(tile, text), localeTag)
      : all;
    return (
      <div className="soundboard-tab-body">
        {searchable && (
          <HubSearchField value={query} onValueChange={setQuery} label={text.search}
            placeholder={text.search} clearLabel={text.clearSearch} className="soundboard-search" />
        )}
        {shown.length === 0
          ? <p className="soundboard-no-match">{text.noMatches}</p>
          : <SoundGrid tiles={shown} columns={mobile ? 3 : 4} live={live} waitSeconds={waitSeconds}
              cooldownKey={cooldown?.key ?? null} text={text} actions={actions} />}
      </div>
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
    <div className="soundboard-panel" data-mobile={mobile || undefined} onKeyDown={onPanelKey}
      aria-keyshortcuts="M">
      <div className="soundboard-head">
        <HubIconButton size="sm" label={settings.muted ? text.unmute : text.mute} pressed={settings.muted}
          icon={settings.muted ? <VolumeX size={16} /> : <Volume2 size={16} />}
          onClick={() => actions.setMuted(!settings.muted)} />
        <HubSlider className="soundboard-volume" label={text.volume} value={settings.gainPercent}
          min={0} max={MAX_SOUNDBOARD_GAIN_PERCENT} step={VOLUME_STEP_PERCENT} format={text.volumeValue}
          disabled={settings.muted}
          onValueChange={(value) => actions.setGain(value, false)}
          onValueCommit={(value) => actions.setGain(value, true)} />
        {access.manage && (
          <HubButton size="sm" variant="link" onClick={onManage}>{text.manage}</HubButton>
        )}
        <HubMenu label={text.more}
          trigger={{ kind: "icon", icon: <MoreHorizontal size={16} aria-hidden="true" />, size: "compact" }}
          items={[{ id: "credits", label: text.credits, icon: <Info size={15} aria-hidden="true" />,
            onSelect: () => setCredits(true) }]} />
      </div>
      {credits
        ? <SoundCredits text={text} onBack={() => setCredits(false)} />
        : <HubTabs label={text.packs} value={tab} closeLabel={() => ""}
            onValueChange={(value) => { setTab(value as SoundboardTab); setQuery(""); }}
            items={tabs.map((id) => ({ id, label: label[id], content: body(id) }))} />}
    </div>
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

function SoundGrid({ tiles, columns, live, waitSeconds, cooldownKey, text, actions }: {
  tiles: readonly SoundTile[];
  columns: number;
  live: {
    fetching: ReadonlySet<string>;
    playingKey: string | null;
    coolingDown: boolean;
    previewingKey: string | null;
  };
  waitSeconds: number;
  cooldownKey: string | null;
  text: SoundboardText;
  actions: SoundboardActions;
}) {
  const [focus, setFocus] = useState(0);
  const grid = useRef<HTMLDivElement>(null);
  const current = Math.min(focus, tiles.length - 1);

  function focusTile(index: number) {
    setFocus(index);
    grid.current?.querySelectorAll<HTMLButtonElement>("[data-soundboard-tile]")[index]?.focus();
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>, index: number, tile: SoundTile) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const next = soundGridMove(index, event.key, tiles.length, columns);
    if (next !== null) {
      event.preventDefault();
      focusTile(next);
      return;
    }
    if (event.key === "p" || event.key === "P") {
      event.preventDefault();
      actions.preview(tile);
    } else if (event.key === "f" || event.key === "F") {
      event.preventDefault();
      if (tile.reachable) actions.toggleFavourite(tile.ref);
    }
  }

  return (
    <div ref={grid} className="soundboard-grid" role="group" aria-label={text.grid}>
      {tiles.map((tile, index) => (
        <SoundTileView key={tile.key} tile={tile} state={soundTileState(tile, live)}
          previewing={tile.key === live.previewingKey}
          focusable={index === current} wait={tile.key === cooldownKey ? waitSeconds : 0} text={text}
          actions={actions} onFocus={() => setFocus(index)}
          onKeyDown={(event) => onKeyDown(event, index, tile)} />
      ))}
    </div>
  );
}

function SoundTileView({ tile, state, previewing, focusable, wait, text, actions, onFocus, onKeyDown }: {
  tile: SoundTile;
  state: SoundTileState;
  /** This tile's preview plays now: its button stops it. */
  previewing: boolean;
  focusable: boolean;
  /** The seconds left of the cooldown, on the tile that was refused. */
  wait: number;
  text: SoundboardText;
  actions: SoundboardActions;
  onFocus(): void;
  onKeyDown(event: KeyboardEvent<HTMLDivElement>): void;
}) {
  const { localeTag } = useI18n();
  const name = soundTileName(tile, text);
  const held = useRef<{ timer: number; fired: boolean } | null>(null);
  const plays = soundTilePlays(state) || state === "remote";
  const seconds = tile.durationMs === null ? null
    : text.seconds(new Intl.NumberFormat(localeTag, { maximumFractionDigits: 1 }).format(tile.durationMs / 1000));
  const meta = state === "unavailable" ? text.notEveryone
    : state === "comingSoon" ? text.comingSoon
      : state === "cooldown" && wait > 0 ? text.wait(wait)
          : state === "playing" ? text.playing
            : seconds;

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
    <div className="soundboard-tile" data-state={state} data-favourite={tile.favourite || undefined}
      data-wait={wait > 0 || undefined} onKeyDown={onKeyDown}>
      <button type="button" data-soundboard-tile="" className="soundboard-tile-main"
        tabIndex={focusable ? 0 : -1} aria-label={text.play(name)} aria-disabled={!plays || undefined}
        aria-keyshortcuts="P F" aria-busy={state === "downloading" || undefined}
        aria-description={state === "remote" ? text.notDownloaded : undefined}
        onFocus={onFocus}
        onPointerDown={startHold} onPointerUp={endHold} onPointerLeave={endHold} onPointerCancel={dropHold}
        onContextMenu={(event) => { if (held.current !== null) event.preventDefault(); }}
        onClick={() => {
          const fired = held.current?.fired === true;
          held.current = null;
          if (!fired && plays) actions.press(tile);
        }}>
        <span className="soundboard-tile-emoji" aria-hidden="true">
          {tile.emoji ?? <AudioLines size={22} />}
        </span>
        <span className="soundboard-tile-name" dir="auto" data-user-text={tile.userName !== null ? "" : undefined}>
          {name}
        </span>
        <span className="soundboard-tile-meta">
          {state === "downloading"
            ? <HubLoading size="inline" label={text.downloading} />
            : state === "remote" ? <><Download size={12} aria-hidden="true" />{meta}</> : meta}
        </span>
        {state === "playing" && (
          <span className="soundboard-eq" aria-hidden="true"><i /><i /><i /></span>
        )}
      </button>
      <button type="button" tabIndex={-1} className="soundboard-tile-star"
        aria-pressed={tile.favourite} disabled={!tile.reachable && !tile.favourite}
        aria-label={tile.favourite ? text.unfavourite(name) : text.favourite(name)}
        onClick={() => actions.toggleFavourite(tile.ref)}>
        <Star size={14} aria-hidden="true" />
      </button>
      <button type="button" tabIndex={-1} className="soundboard-tile-preview"
        disabled={!tile.reachable || !tile.shipped}
        aria-label={previewing ? text.stopPreview(name) : text.preview(name)} aria-pressed={previewing}
        onClick={() => (previewing ? void actions.stopPreview() : actions.preview(tile))}>
        {previewing ? <Square size={14} aria-hidden="true" /> : <Headphones size={14} aria-hidden="true" />}
      </button>
    </div>
  );
}

function creditLine(entry: DefaultSoundManifestEntry, text: SoundboardText): string {
  const credit = entry.credit;
  if (credit.kind === "freesound") return text.creditFreesound(credit.author, freesoundPage(credit.soundNumber));
  return credit.kind === "ownRecording" ? text.creditOwnRecording : text.creditOwnSynthesis;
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
            <span className="soundboard-credit-line">{creditLine(entry, text)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

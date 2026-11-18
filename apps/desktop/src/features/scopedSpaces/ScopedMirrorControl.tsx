import { HardDriveDownload } from "lucide-react";
import { useEffect, useState } from "react";
import { commandErrorCode } from "../../bridge/commandErrors";
import { listenForMirrorRevoked, type MirrorSpaceStatus } from "../../bridge/scopedMirrorBridge";
import { readSpaceWakers, writeSpaceWaker, type SpaceWakersSnapshot } from "../../bridge/scopedSpaceWakeBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes } from "../../i18n/format";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import type { HubMenuCheckboxItem } from "../../shared/ui/primitive/menuModel";
import {
  CUSTOM_STOP, GIB, MAX_CUSTOM_LIMIT_GB, MIRROR_LIMIT_PRESETS_GB, UNLIMITED_STOP,
  customGbFor, customLimitBytes, limitForStop, stopForLimit,
} from "./mirrorLimitModel";
import { mirrorSpaces, useMirrorSpaces } from "./mirrorSpacesStore";

/** The OFF question's answer to "also delete what it kept?", filled in as it is answered. */
interface FreeChoice { free: boolean }

function FreeKeptChoice({ choice, size }: { choice: FreeChoice; size: string }) {
  const { messages } = useI18n();
  const [free, setFree] = useState(choice.free);
  return <HubCheckbox checked={free} label={messages.scopedSpaces.mirrorFreeKept(size)}
    onCheckedChange={next => { choice.free = next; setFree(next); }} />;
}

const asking = new Set<string>();
export function useMirrorControls(accountId?: string) {
  const state = useMirrorSpaces(), { messages, localeTag } = useI18n(), confirm = useConfirm();
  const text = messages.scopedSpaces;
  return (spaceId: string) => {
    const expectedAccount = accountId ?? state.binding?.accountId;
    const checked = state.requested?.spaceId === spaceId ? state.requested.enabled : state.spaces.has(spaceId);
    const disabled = state.binding === null || state.requested !== null ||
      (expectedAccount !== undefined && state.binding.accountId !== expectedAccount);
    const status = state.spaces.has(spaceId) ? state.status.get(spaceId) ?? null : null;
    async function change(enabled: boolean) {
      if (disabled || !mirrorSpaces.current(spaceId, expectedAccount)) return;
      const key = `${expectedAccount}:${spaceId}`;
      const choice: FreeChoice = { free: false };
      const held = status?.heldBytes ?? 0;
      const action = async () => {
        const free = !enabled && choice.free;
        const result = await mirrorSpaces.set(spaceId, enabled, expectedAccount, free);
        if (result === "saved" && enabled) mirrorSpaces.explain(spaceId);
        if (result === "saved" && free) {
          toast.show({ tone: "positive", title: text.mirrorFreed(formatBytes(held, localeTag, messages.common.units)) });
        }
        return result === "saved" ? { ok: true as const }
          : { ok: false as const, message: result === "not_permitted" ? text.mirrorNotPermitted : text.mirrorNotSaved };
      };
      if (enabled && mirrorSpaces.explained(spaceId)) {
        const result = await action();
        if (!result.ok) toast.show({ tone: "danger", title: text.mirrorOnDevice, description: result.message });
        return;
      }
      if (asking.has(key)) return;
      asking.add(key);
      try {
        await confirm(enabled ? {
          title: text.mirrorOnDevice,
          description: text.mirrorHelp,
          confirmLabel: text.mirrorEnable,
          target: { key: `mirror:${key}`, isCurrent: () => mirrorSpaces.current(spaceId, expectedAccount) },
          action,
        } : {
          title: text.mirrorOffTitle,
          description: text.mirrorOffHelp,
          // Nothing kept, nothing to offer deleting.
          ...(held > 0 ? { details: <FreeKeptChoice choice={choice} size={formatBytes(held, localeTag, messages.common.units)} /> } : {}),
          confirmLabel: text.mirrorTurnOff,
          target: { key: `mirror-off:${key}`, isCurrent: () => mirrorSpaces.current(spaceId, expectedAccount) },
          action,
        });
      } finally {
        asking.delete(key);
      }
    }
    return { checked, disabled, busy: state.requested !== null, failed: state.failed, status, change };
  };
}
export function useMirrorControl(spaceId: string, accountId?: string) { return useMirrorControls(accountId)(spaceId); }
export function mirrorMenuEntry(control: ReturnType<typeof useMirrorControl>, label: string): HubMenuCheckboxItem {
  return {
    kind: "checkbox", id: "mirror-on-device", label,
    icon: <HardDriveDownload aria-hidden="true" />,
    checked: control.checked, disabled: control.disabled,
    onCheckedChange: enabled => { void control.change(enabled); },
  };
}
export function ScopedMirrorControl({ spaceId }: { spaceId: string }) {
  const control = useMirrorControl(spaceId), { messages } = useI18n(), text = messages.scopedSpaces;
  const waker = useSpaceWaker(spaceId);
  return <>
    <HubSwitch label={text.mirrorOnDevice} description={text.mirrorHelp} checked={control.checked}
      disabled={control.disabled} busy={control.busy} onCheckedChange={enabled => { void control.change(enabled); }} />
    {!control.checked && (
      <div data-scope="space-waker" data-part="switch">
        <HubSwitch label={text.wakerOnDevice} description={text.wakerHelp} checked={waker.checked}
          disabled={waker.snapshot === null || waker.busy} busy={waker.busy}
          onCheckedChange={enabled => { void waker.change(enabled); }} />
        <HubTermTip term="spaceWaker" />
        {(waker.failed || waker.refused) && (
          <p role="alert">{waker.refused ? text.wakerNotPermitted : text.wakerNotSaved}</p>
        )}
      </div>
    )}
    {control.status !== null && <MirrorLimitRow spaceId={spaceId} status={control.status} disabled={control.disabled} />}
    {control.failed && <p role="alert">{text.mirrorNotSaved}</p>}
  </>;
}

/**
 * The device's wake choice for one Space. It is deliberately independent of
 * the mirror: turning the mirror on makes this device a waker anyway and the
 * switch hides; an admin without a mirror turns it on here.
 */
function useSpaceWaker(spaceId: string) {
  const [snapshot, setSnapshot] = useState<SpaceWakersSnapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [refused, setRefused] = useState(false);
  useEffect(() => {
    let alive = true;
    readSpaceWakers()
      .then(next => { if (alive) setSnapshot(next); })
      .catch(() => { if (alive) setFailed(true); });
    return () => { alive = false; };
  }, []);
  async function change(enabled: boolean) {
    if (snapshot === null || busy) return;
    setBusy(true); setFailed(false); setRefused(false);
    try {
      const next = await writeSpaceWaker(snapshot.binding, spaceId, enabled);
      setSnapshot(next);
      setFailed(!next.saved);
    } catch (error) {
      if (commandErrorCode(error) === "scoped_wake_not_permitted") setRefused(true);
      else setFailed(true);
    } finally {
      setBusy(false);
    }
  }
  return { snapshot, checked: snapshot?.spaceIds.includes(spaceId) ?? false, busy, failed, refused, change };
}

/**
 * The storage limit of a Space being mirrored, under its switch: the label and what the mirror
 * holds of it on the left, the slider on the right (presets, Unlimited, Custom), and with Custom a
 * whole-GB field beside it. Each change saves at once: the slider on release, the field on commit.
 */
function MirrorLimitRow({ spaceId, status, disabled }: { spaceId: string; status: MirrorSpaceStatus; disabled: boolean }) {
  const { messages, localeTag } = useI18n(), text = messages.scopedSpaces, units = messages.common.units;
  const [custom, setCustom] = useState(false);
  const stop = stopForLimit(status.limitBytes, custom), customGb = customGbFor(status.limitBytes);
  const bytes = (value: number) => formatBytes(value, localeTag, units);
  const stopLabel = (index: number) => index === UNLIMITED_STOP ? text.mirrorLimitUnlimited
    : index === CUSTOM_STOP ? text.mirrorLimitCustom : bytes((MIRROR_LIMIT_PRESETS_GB[index] ?? 0) * GIB);
  async function save(limitBytes: number | null) {
    if (limitBytes === status.limitBytes) return;
    if (await mirrorSpaces.setLimit(spaceId, limitBytes) !== "saved") {
      toast.show({ tone: "danger", title: text.mirrorLimit, description: text.mirrorNotSaved });
    }
  }
  const usage = status.limitBytes === null ? text.mirrorUsageUnlimited(bytes(status.heldBytes))
    : text.mirrorUsage(bytes(status.heldBytes), bytes(status.limitBytes));
  return (
    <div data-scope="mirror-control" data-part="limit" data-at-limit={status.atLimit ? "" : undefined}
      className="hub-has-scope hub-scope-mirror-control hub-has-part hub-part-limit"
    >
      <span data-scope="mirror-control" data-part="limit-text"
        className="hub-has-scope hub-scope-mirror-control hub-has-part hub-part-limit-text"
      >
        <b>{text.mirrorLimit}</b>
        <span data-scope="mirror-control" data-part="usage" data-numeric=""
          className="hub-has-scope hub-scope-mirror-control hub-has-part hub-part-usage"
        >
          {usage}
        </span>
      </span>
      <span data-scope="mirror-control" data-part="limit-controls"
        className="hub-has-scope hub-scope-mirror-control hub-has-part hub-part-limit-controls"
      >
        <HubSlider label={text.mirrorLimit} value={stop} min={0} max={CUSTOM_STOP} step={1} format={stopLabel}
          disabled={disabled} onValueCommit={next => {
            setCustom(next === CUSTOM_STOP);
            void save(limitForStop(next, customGb));
          }} />
        {stop === CUSTOM_STOP && (
          <HubNumberField label={text.mirrorLimitCustomLabel} unit={units.gibibyte} value={customGb}
            min={1} max={MAX_CUSTOM_LIMIT_GB} step={1} disabled={disabled} rangeMessage={text.mirrorLimitCustomRange}
            decrementLabel={messages.ui.numberField.decrement} incrementLabel={messages.ui.numberField.increment}
            onCommit={gb => {
              const limit = customLimitBytes(gb);
              if (limit !== null) void save(limit);
            }} />
        )}
      </span>
    </div>
  );
}

/**
 * Bridges `scoped-mirror-revoked` to the toast deck: the local member lost the standing to mirror a
 * Space, the backend turned its mirror off for good, and this says so once. Renders nothing.
 */
export function MirrorRevokedToast() {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  useEffect(() => {
    let disposed = false, unlisten: (() => void) | null = null;
    listenForMirrorRevoked(({ spaceId, accountId }) => {
      if (!mirrorSpaces.revoked(spaceId, accountId)) return;
      toast.show({ tone: "warning", title: text.mirrorRevoked, dedupeKey: `mirror-revoked:${spaceId}` });
    }).then(stop => { if (disposed) stop(); else unlisten = stop; }).catch(() => {});
    return () => { disposed = true; unlisten?.(); };
  }, [text.mirrorRevoked]);
  return null;
}

/** Each pause of mirror fetching for a nearly full disk, told once in a toast. */
let toldDiskPauses = 0;
export function MirrorDiskNotice() {
  const state = useMirrorSpaces(), { messages } = useI18n(), text = messages.scopedSpaces;
  const paused = [...state.status.values()].some(status => status.pausedForDisk);
  useEffect(() => {
    if (state.diskPauses <= toldDiskPauses) return;
    toldDiskPauses = state.diskPauses;
    if (paused) toast.show({ tone: "warning", title: text.mirrorPausedDiskFull, dedupeKey: "mirror-disk-paused" });
  }, [state.diskPauses, paused, text]);
  return null;
}

/**
 * Each time a mirror reaches its storage limit, told once in a toast. A Space already at its
 * limit when it is first seen (at startup) is not told again.
 */
const atLimitSeen = new Map<string, boolean>();
export function MirrorLimitNotice() {
  const state = useMirrorSpaces(), { messages } = useI18n(), text = messages.scopedSpaces;
  useEffect(() => {
    for (const spaceId of [...atLimitSeen.keys()]) if (!state.status.has(spaceId)) atLimitSeen.delete(spaceId);
    for (const [spaceId, status] of state.status) {
      const before = atLimitSeen.get(spaceId);
      atLimitSeen.set(spaceId, status.atLimit);
      if (before === false && status.atLimit) {
        toast.show({ tone: "warning", title: text.mirrorAtLimit, dedupeKey: `mirror-at-limit:${spaceId}` });
      }
    }
  }, [state.status, text]);
  return null;
}

// The app logo's quiet sync state: no mark while idle, a ring while syncing,
// a dot for a real problem. Hovering the mark previews the status on desktop,
// a click pins it; on a phone a tap opens the same rows as a sheet.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { BrandBird } from "../../shared/ui/brand/BrandBird";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { SyncStatusPopover, SyncStatusSheet } from "./SyncStatusPopover";
import { syncLogoState } from "./syncStatusModel";
import { startSyncStatus, syncStatusStore } from "./syncStatusStore";

function useSyncLogo(accountId: string) {
  useEffect(() => startSyncStatus(accountId), [accountId]);
  const status = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.status : null);
  const failed = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.failed : false);
  return syncLogoState(status, failed);
}

/**
 * The screen box of what the bird actually draws: a look may draw its bird
 * off-centre inside its own box (the pixel bird stands on the street), so the
 * ring follows the drawing, falling back to the element's box.
 */
function drawnBox(bird: SVGSVGElement): { left: number; top: number; width: number; height: number } {
  const element = bird.getBoundingClientRect();
  try {
    const box = bird.getBBox();
    const matrix = bird.getScreenCTM();
    if (!matrix || box.width <= 0 || box.height <= 0) return element;
    const left = matrix.a * box.x + matrix.e;
    const top = matrix.d * box.y + matrix.f;
    return { left, top, width: matrix.a * box.width, height: matrix.d * box.height };
  } catch {
    return element;
  }
}

/** Gap between the bird and its ring, in px. */
const RING_GAP = 3;

/**
 * Where the look's bird sits inside the wordmark: every look draws its own
 * wordmark with its own bird size and offset, so the trigger and its ring are
 * placed on the measured bird, never on a fixed box.
 */
function useMarkFrame() {
  const root = useRef<HTMLSpanElement>(null);
  const [frame, setFrame] = useState<CSSProperties>();
  useLayoutEffect(() => {
    const host = root.current;
    const bird = host?.querySelector<SVGSVGElement>('svg[data-scope="brand-bird"]');
    if (!host || !bird) return;
    const measure = () => {
      const outer = host.getBoundingClientRect();
      const mark = drawnBox(bird);
      const size = Math.round(Math.max(mark.width, mark.height)) + RING_GAP * 2;
      setFrame({
        "--hub-sync-mark-x": `${mark.left - outer.left + mark.width / 2}px`,
        "--hub-sync-mark-y": `${mark.top - outer.top + mark.height / 2}px`,
        "--hub-sync-mark-size": `${size}px`,
      } as CSSProperties);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(host);
    observer.observe(bird);
    return () => observer.disconnect();
  }, []);
  return { root, frame };
}

/** The desktop wordmark's logo: an overlay trigger over the mark, never its name. */
export function SyncStatusLogo({ accountId, children }: {
  accountId: string;
  children: ReactNode;
}) {
  const { messages } = useI18n();
  const state = useSyncLogo(accountId);
  const { root, frame } = useMarkFrame();
  return (
    <span ref={root} className="hub-sync-logo" data-sync-state={state} style={frame}>
      {children}
      <SyncStatusPopover accountId={accountId} trigger={{
        render: (props) => (
          <button {...props} className="hub-sync-logo-trigger" data-sync-logo-trigger=""
            aria-label={messages.syncStatus.label} />
        ),
      }} />
    </span>
  );
}

/** The phone header's logo button: a tap opens the status sheet. */
export function SyncStatusMobileLogo({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const state = useSyncLogo(accountId);
  return (
    <>
      <HubIconButton
        ref={trigger}
        label={messages.syncStatus.label}
        icon={<span className="hub-sync-logo-mark" data-sync-state={state}><BrandBird size={30} /></span>}
        className="mobile-header-logo"
        data-sync-logo-trigger=""
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      />
      <SyncStatusSheet accountId={accountId} open={open} onClose={() => setOpen(false)}
        opener={trigger.current} />
    </>
  );
}

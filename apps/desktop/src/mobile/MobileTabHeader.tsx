import { Search } from "lucide-react";
import { createContext, useContext, useEffect, useRef, useState, type FocusEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import { MobileHeaderSearch } from "./MobileHeaderSearch";
import { mobileReducedMotion } from "./mobileSpring";
import { MobileHeaderTool } from "./MobileHeaderTool";
import { tokenTime } from "../shared/ui/overlay/useHubFloating";

export type MobileTab = "people" | "messages" | "home" | "spaces" | "settings";

/** The top-level tab whose root the phone shell shows now; null on every pushed page and open chat. */
export const MobileTabContext = createContext<MobileTab | null>(null);

export function useMobileTab(): MobileTab | null {
  return useContext(MobileTabContext);
}

export interface MobileTabSearchProps {
  value: string;
  onValueChange(value: string): void;
  label: string;
  clearLabel: string;
  resultCountLabel?: string;
  onSubmit?(value: string): void;
  submitMode?: "live" | "enter";
}

/**
 * A top-level tab's own parts of the shell's one app bar (owner's iPhone pass, item 9): the search
 * (an icon that opens into a field, the way Telegram and WhatsApp do) and the "+" action, after the
 * shell's left-aligned title. Renders nothing while `tab` is not the root on screen, so a list the
 * shell moves into a drawer keeps its own inline controls instead.
 */
export function MobileTabHeader({ tab, search, action }: { tab: MobileTab; search?: MobileTabSearchProps; action?: ReactNode }) {
  if (useMobileTab() !== tab) return null;
  return <>
    {search !== undefined && <MobileTabSearch {...search} />}
    {action !== undefined && <MobileHeaderTool>{action}</MobileHeaderTool>}
  </>;
}

function MobileTabSearch({ value, onValueChange, label, clearLabel, resultCountLabel, onSubmit, submitMode }: MobileTabSearchProps) {
  const [open, setOpen] = useState(value !== "");
  const field = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const refocus = useRef(false);
  // Back returns the focus to the icon once the bar has put its tools back (a frame later).
  useEffect(() => {
    if (open || !refocus.current) return undefined;
    refocus.current = false;
    const frame = requestAnimationFrame(() => trigger.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [open]);
  // Focused inside the tap itself (the bar shows the field in the same flush): iOS raises its keyboard only then.
  function expand() {
    const origin = trigger.current?.getBoundingClientRect();
    flushSync(() => setOpen(true));
    if (origin && field.current && !mobileReducedMotion()) {
      const width = field.current.getBoundingClientRect().width;
      const ratio = width > 0 ? Math.max(0.05, origin.width / width) : 0.05;
      field.current.style.transformOrigin = "left center";
      field.current.animate([{ transform: `scaleX(${ratio})`, opacity: 0 }, { transform: "scaleX(1)", opacity: 1 }],
        { duration: tokenTime(field.current, "--hub-motion-morph"), easing: getComputedStyle(field.current).getPropertyValue("--hub-ease-settle").trim() });
    }
    field.current?.querySelector("input")?.focus();
  }
  function close() {
    onValueChange("");
    refocus.current = true;
    setOpen(false);
  }
  // Collapses as the field loses focus while empty; a query keeps it open over the filtered list.
  function blur(event: FocusEvent<HTMLDivElement>) {
    if (value !== "" || (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget))) return;
    setOpen(false);
  }
  // The search always lives in the shell's one search slot, closed or open, so the page's own
  // actions sit to its left and the bell stays pinned at the end (#m27).
  return <MobileHeaderSearch open={open} onClose={close}>
    {open ? <div ref={field} className="mobile-tab-search" onBlur={blur}>
      <HubSearchField value={value} onValueChange={onValueChange} label={label} placeholder={label} clearLabel={clearLabel}
        resultCountLabel={resultCountLabel} onSubmit={onSubmit} submitMode={submitMode} />
    </div> : <HubIconButton ref={trigger} label={label} icon={<Search size={24} />} aria-expanded={false}
      data-mobile-action="search" onClick={expand} />}
  </MobileHeaderSearch>;
}

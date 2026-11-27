import type { CSSProperties } from "react";
import { Building2, House, MessageCircle, Settings, Users } from "lucide-react";
import "./MobileNavigation.css";
import { useMobileKit, useMobileSlot, type MobileDestination } from "../shared/theme/mobileKit";
import { mobileHaptic } from "./mobileHaptic";

const classicIcons = { people: Users, messages: MessageCircle, home: House, spaces: Building2, settings: Settings };

/** The look's glyph for a tab, else the classic icon. */
function Glyph({ id }: { id: MobileDestination }) {
  const KitGlyph = useMobileSlot("MobileTabGlyph");
  if (KitGlyph !== null) return <KitGlyph id={id} />;
  const Icon = classicIcons[id];
  return <Icon className="mobile-navigation-glyph" size={24} aria-hidden="true" />;
}

/** Five familiar destinations, drawn in each look's own street/signage language. */
export function MobileNavigation({ items, label, onNavigate }: {
  items: readonly {
    id: MobileDestination;
    label: string;
    destination: string;
    active: boolean;
    firstRun?: { hint: "spaces" | "friends"; placement: string };
  }[];
  label: string;
  onNavigate(destination: string): void;
}) {
  const active = Math.max(0, items.findIndex(item => item.active));
  const kit = useMobileKit();
  const Bed = kit.slots?.MobileTabBed, Marker = kit.slots?.MobileTabMarker;
  const tabHaptic = kit.haptics?.tab;
  return <nav className="mobile-tabs mobile-navigation" aria-label={label}>
    <div className="mobile-navigation-bed" aria-hidden="true">{Bed && <Bed index={active} count={items.length} />}</div>
    <div className="mobile-navigation-track" style={{ "--mobile-navigation-index": active, "--mobile-navigation-count": items.length } as CSSProperties}>
      <div className="mobile-navigation-marker" aria-hidden="true">{Marker && <Marker index={active} count={items.length} />}</div>
      {items.map((item, index) => <button key={item.id} type="button" className="mobile-navigation-stop" data-mobile-tab={item.id}
        {...(item.firstRun === undefined
          ? undefined
          : {
              "data-first-run-hint": item.firstRun.hint,
              "data-first-run-placement": item.firstRun.placement,
            })}
        aria-label={item.label} aria-current={item.active ? "page" : undefined} onClick={() => { if (tabHaptic !== undefined && !item.active) mobileHaptic(tabHaptic); onNavigate(item.destination); }}>
        <span className="mobile-navigation-code" aria-hidden="true">{String(index + 1).padStart(2, "0")}</span>
        <span className="mobile-navigation-icon" aria-hidden="true"><Glyph id={item.id} /></span>
        <span className="mobile-navigation-label">{item.label}</span>
      </button>)}
    </div>
  </nav>;
}

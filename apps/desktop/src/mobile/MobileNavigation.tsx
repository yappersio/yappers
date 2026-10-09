import type { CSSProperties } from "react";
import { Activity, Building2, Home, MessageCircle } from "lucide-react";
import "./MobileNavigation.css";
import { useI18n } from "../i18n/I18nProvider";
import { useMobileKit, useMobileSlot, type MobileDestination } from "../shared/theme/mobileKit";
import { mobileHaptic } from "./mobileHaptic";

const tabCopy = {
  en: { home: "Home", messages: "Messages", spaces: "Spaces", activity: "Activity" },
  tr: { home: "Ana", messages: "Mesajlar", spaces: "Spaces", activity: "Etkinlik" },
} as const;

const classicIcons = { home: Home, messages: MessageCircle, spaces: Building2, activity: Activity };

/** The look's glyph for a tab, else the classic icon. */
function Glyph({ id }: { id: MobileDestination }) {
  const KitGlyph = useMobileSlot("MobileTabGlyph");
  if (KitGlyph !== null) return <KitGlyph id={id} />;
  const Icon = classicIcons[id];
  return <Icon className="mobile-navigation-glyph" size={24} aria-hidden="true" />;
}

/** Four familiar destinations, drawn in each look's own street/signage language. */
export function MobileNavigation({ items, label, onNavigate }: {
  items: readonly { id: MobileDestination; label: string; destination: string; active: boolean }[];
  label: string;
  onNavigate(destination: string): void;
}) {
  const active = Math.max(0, items.findIndex(item => item.active));
  const { locale } = useI18n();
  const kit = useMobileKit();
  const Bed = kit.slots?.MobileTabBed, Marker = kit.slots?.MobileTabMarker;
  const tabHaptic = kit.haptics?.tab;
  return <nav className="mobile-tabs mobile-navigation" aria-label={label}>
    <div className="mobile-navigation-bed" aria-hidden="true">{Bed && <Bed index={active} count={items.length} />}</div>
    <div className="mobile-navigation-track" style={{ "--mobile-navigation-index": active } as CSSProperties}>
      <div className="mobile-navigation-marker" aria-hidden="true">{Marker && <Marker index={active} count={items.length} />}</div>
      {items.map((item, index) => <button key={item.id} type="button" className="mobile-navigation-stop" data-mobile-tab={item.id}
        aria-label={item.label} title={item.label} aria-current={item.active ? "page" : undefined} onClick={() => { if (tabHaptic !== undefined && !item.active) mobileHaptic(tabHaptic); onNavigate(item.destination); }}>
        <span className="mobile-navigation-code" aria-hidden="true">{String(index + 1).padStart(2, "0")}</span>
        <span className="mobile-navigation-icon" aria-hidden="true"><Glyph id={item.id} /></span>
        <span className="mobile-navigation-label">{tabCopy[locale][item.id]}</span>
      </button>)}
    </div>
  </nav>;
}

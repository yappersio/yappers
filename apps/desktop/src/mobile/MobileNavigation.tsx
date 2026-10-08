import type { CSSProperties } from "react";
import { Activity, Home, MessageCircle, UserRound } from "lucide-react";
import "./MobileNavigation.css";

export type MobileDestination = "home" | "messages" | "activity" | "you";
const classicIcons = { home: Home, messages: MessageCircle, activity: Activity, you: UserRound };
const pixelPaths = {
  home: "M8 2h8v2h2v2h2v2h2v12h-8v-8h-4v8H2V8h2V6h2V4h2z M6 10v6h2v-6z M16 10v6h2v-6z",
  messages: "M2 4h18v14H10v2H8v2H4v-4H2z M6 8v2h10V8z M6 12v2h6v-2z",
  activity: "M2 18h20v2H2z M4 12h4v4H4z M10 6h4v10h-4z M16 2h4v14h-4z",
  you: "M8 2h8v2h2v8h-2v2H8v-2H6V4h2z M6 16h12v2h2v4H4v-4h2z",
};
function Glyph({ id }: { id: MobileDestination }) {
  const Icon = classicIcons[id];
  return <>
    <Icon className="mobile-navigation-glyph mobile-navigation-glyph-default" size={24} aria-hidden="true" />
    <svg className="mobile-navigation-glyph mobile-navigation-glyph-pixel" width="24" height="24" viewBox="0 0 24 24" fill="currentColor" fillRule="evenodd" shapeRendering="crispEdges" aria-hidden="true"><path d={pixelPaths[id]} /></svg>
    <svg className="mobile-navigation-glyph mobile-navigation-glyph-relay" width="26" height="26" viewBox="0 0 26 26" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      {id === "home" ? <><path d="M5 23V5l4-3h13v18l-4 3H5Z" /><path d="M10 23V7h8v16M14 14h2" /></>
        : id === "messages" ? <><path d="M3 3h17l3 3v14H9l-6 4V3Z" /><path d="M7 8h12M7 12h12M7 16h6" /></>
        : id === "activity" ? <><path d="M2 22V5l3-3h19M2 22h20l2-3V2M5 17h4l3-8 4 10 3-6h4" /><path d="M7 3v3M16 3v3M3 8h3" /></>
        : <><path d="M3 4h17l3 3v16H6l-3-3V4Z" /><circle cx="10" cy="11" r="3" /><path d="M6 19v-2c0-2 8-2 8 0v2M17 10h3M17 14h3M17 18h3" /></>}
    </svg>
  </>;
}

/** Four familiar destinations, drawn in each look's own street/signage language. */
export function MobileNavigation({ items, label, onNavigate }: {
  items: readonly { id: MobileDestination; label: string; destination: string; active: boolean }[];
  label: string;
  onNavigate(destination: string): void;
}) {
  const active = Math.max(0, items.findIndex(item => item.active));
  return <nav className="mobile-tabs mobile-navigation" aria-label={label}>
    <div className="mobile-navigation-bed" aria-hidden="true" />
    <div className="mobile-navigation-track" style={{ "--mobile-navigation-index": active } as CSSProperties}>
      <div className="mobile-navigation-marker" aria-hidden="true" />
      {items.map((item, index) => <button key={item.id} type="button" className="mobile-navigation-stop" data-mobile-tab={item.id}
        aria-label={item.label} title={item.label} aria-current={item.active ? "page" : undefined} onClick={() => onNavigate(item.destination)}>
        <span className="mobile-navigation-code" aria-hidden="true">{String(index + 1).padStart(2, "0")}</span>
        <span className="mobile-navigation-icon" aria-hidden="true"><Glyph id={item.id} /></span>
        <span className="mobile-navigation-label">{item.label}</span>
      </button>)}
    </div>
  </nav>;
}

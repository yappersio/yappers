import type { LookId } from "../../theme/experiences";

/** The phone's poster, hazard strip and numbered control rail, in Relay's own ink. */
export function PhonePreviewArt({ look }: { look: LookId }) {
  return <svg data-scope="preview-art" data-part="root" data-form="phone" data-look={look} aria-hidden="true"
    className="hub-scope-preview-art hub-part-root" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice">
    <rect width="100" height="120" fill="var(--hub-surface-chrome-solid)"/>
    <path d="M6 7H34M6 12H94" stroke="var(--hub-accent)" strokeWidth="2"/>
    <path d="M7 19H87L93 25V61H7Z" fill="var(--hub-surface-nav-solid)" stroke="var(--hub-line-strong)"/>
    <path d="M8 20H86L92 26V43H8Z" fill="var(--hub-accent-soft)"/>
    <path d="M8 39L24 27L35 35L53 24L73 37L92 30V43H8Z" fill="var(--hub-accent)" opacity=".45"/>
    <rect x="13" y="49" width="8" height="8" fill="var(--hub-attention)"/>
    <path d="M25 50H62M25 55H46" stroke="var(--hub-text-primary)" strokeWidth="2"/>
    {[70,82,94].map(y=><g key={y}><rect x="8" y={y} width="6" height="6" fill="var(--hub-accent)"/>
      <path d={`M20 ${y}H53M20 ${y+5}H89`} stroke="var(--hub-text-secondary)" strokeWidth="1.5"/></g>)}
    <path d="M6 106H94" stroke="var(--hub-accent)"/>
    {[8,31,54,77].map((x,index)=><g key={x}><path d={`M${x} 109h18v8h-18Z`} fill={index===0?'var(--hub-accent)':'var(--hub-surface-nav-solid)'}/>
      <path d={`M${x+5} 113h8`} stroke={index===0?'var(--hub-text-on-accent)':'var(--hub-text-secondary)'}/></g>)}
  </svg>;
}

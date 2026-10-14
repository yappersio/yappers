import type { LookId } from "../../theme/experiences";

/** The phone's platform sign and four transit stops, against blue hour. */
export function PhonePreviewArt({ look }: { look: LookId }) {
  return <svg data-scope="preview-art" data-part="root" data-form="phone" data-look={look} aria-hidden="true"
    className="hub-scope-preview-art hub-part-root" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice">
    <rect width="100" height="120" fill="var(--hub-surface-chrome-solid)"/>
    <path d="M7 11H93" stroke="var(--hub-accent)"/><circle cx="25" cy="11" r="2" fill="var(--hub-accent)"/>
    <rect x="5" y="18" width="90" height="84" rx="4" fill="var(--hub-surface-reading-solid)" stroke="var(--hub-line-strong)"/>
    <path d="M10 23H90V49H10Z" fill="var(--hub-accent-soft)"/>
    <path d="M10 45V34H22V30H32V38H47V28H60V37H74V32H90V49H10Z" fill="var(--hub-surface-chrome-solid)"/>
    <path d="M10 50H90" stroke="var(--hub-accent)" strokeWidth="2"/>
    <circle cx="18" cy="59" r="4" fill="var(--hub-attention)"/><path d="M28 56H67M28 62H51" stroke="var(--hub-text-primary)" strokeWidth="2"/>
    {[74,84,94].map(y=><g key={y}><circle cx="15" cy={y} r="3" fill="var(--hub-surface-chrome-solid)" stroke="var(--hub-accent)"/>
      <path d={`M23 ${y-1}H55M23 ${y+3}H85`} stroke="var(--hub-text-secondary)" strokeWidth="1.2"/></g>)}
    <path d="M12 108H88" stroke="var(--hub-accent)"/>
    {[17,39,61,83].map((x,index)=><g key={x}><circle cx={x} cy="108" r="3" fill={index===0?'var(--hub-accent)':'var(--hub-surface-chrome-solid)'} stroke="var(--hub-accent)"/>
      <path d={`M${x-6} 115h12`} stroke="var(--hub-text-secondary)"/></g>)}
  </svg>;
}

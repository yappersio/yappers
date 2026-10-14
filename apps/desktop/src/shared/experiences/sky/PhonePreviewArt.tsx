import type { LookId } from "../../theme/experiences";

/** Portholes, a place window and paper reading sheets in the phone picker. */
export function PhonePreviewArt({ look }: { look: LookId }) {
  return <svg data-scope="preview-art" data-part="root" data-form="phone" data-look={look} aria-hidden="true"
    className="hub-scope-preview-art hub-part-root" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice">
    <rect width="100" height="120" fill="var(--hub-accent-soft)"/>
    <path d="M0 21Q12 1 24 18Q38 0 51 17Q70 3 80 20Q96 9 100 25V56H0Z" fill="var(--hub-surface-reading-solid)"/>
    <rect x="5" y="5" width="90" height="10" rx="5" fill="var(--hub-surface-chrome-solid)"/>
    <rect x="5" y="20" width="90" height="80" rx="9" fill="var(--hub-surface-reading-solid)" stroke="var(--hub-line-default)"/>
    <rect x="10" y="25" width="80" height="29" rx="9" fill="var(--hub-accent-soft)"/>
    <path d="M10 48V44H25V39H33V44H45V37H58V45H73V41H90V54H10Z" fill="var(--hub-accent)" opacity=".5"/>
    <circle cx="18" cy="64" r="5" fill="var(--hub-attention)"/><path d="M29 61H69M29 67H51" stroke="var(--hub-text-primary)" strokeWidth="2"/>
    {[79,91].map(y => <g key={y}><circle cx="18" cy={y} r="4" fill="var(--hub-accent-soft)"/>
      <path d={`M29 ${y-2}H66M29 ${y+3}H83`} stroke="var(--hub-text-secondary)" strokeWidth="1.2"/></g>)}
    <rect x="5" y="104" width="90" height="13" rx="6.5" fill="var(--hub-surface-chrome-solid)"/>
    {[17,39,61,83].map((x,i) => <circle key={x} cx={x} cy="110" r="3.5" fill={i===0?'var(--hub-accent)':'var(--hub-surface-selected)'} />)}
  </svg>;
}

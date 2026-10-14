import type { LookId } from "../../theme/experiences";

/** The phone's photographic sheet, framed aperture and metal dial controls. */
export function PhonePreviewArt({ look }: { look: LookId }) {
  return <svg data-scope="preview-art" data-part="root" data-form="phone" data-look={look} aria-hidden="true"
    className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice">
    <rect width="100" height="120" fill="var(--hub-surface-chrome-solid)" />
    <rect x="7" y="6" width="28" height="3" rx="1" fill="var(--hub-text-primary)" />
    <rect x="3" y="17" width="94" height="83" rx="4" fill="var(--hub-accent-soft)" />
    <rect x="10" y="23" width="80" height="28" rx="4" fill="var(--hub-accent)" />
    <path d="M10 39Q34 28 54 39T90 39V51H10Z" fill="var(--hub-text-secondary)" />
    <rect x="10" y="23" width="80" height="28" rx="4" fill="none" stroke="var(--hub-line-strong)" />
    <circle cx="82" cy="31" r="5" fill="var(--lens-graphite)" stroke="var(--hub-text-secondary)" />
    <circle cx="18" cy="43" r="3" fill="var(--hub-text-on-art)" />
    <rect x="24" y="41" width="25" height="2" fill="var(--hub-text-on-art)" />
    <rect x="24" y="45" width="18" height="1" fill="var(--hub-text-on-art)" />
    {[59,72,85].map(y=><g key={y}>
      <circle cx="14" cy={y+3} r="4" fill="var(--hub-accent-soft)" stroke="var(--hub-line-strong)" />
      <rect x="23" y={y} width="27" height="2" rx="1" fill="var(--hub-text-primary)" />
      <rect x="23" y={y+5} width="64" height="1.5" fill="var(--hub-text-secondary)" />
    </g>)}
    {[5,29,53,77].map((x,index)=><g key={x}>
      <circle cx={x+9.5} cy="109" r="4" fill="var(--hub-surface-reading-solid)" stroke="var(--hub-line-strong)" />
      <rect x={x+4} y="113" width="11" height="1" fill="var(--hub-text-secondary)" />
      {index===0&&<circle cx={x+9.5} cy="117" r=".8" fill="var(--hub-attention)" />}
    </g>)}
  </svg>;
}

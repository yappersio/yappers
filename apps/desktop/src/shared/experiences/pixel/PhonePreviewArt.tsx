import type { LookId } from "../../theme/experiences";

/** A miniature city bar, framed plates and sprite rows, in either scheme. */
export function PhonePreviewArt({ look }: { look: LookId }) {
  return <svg data-scope="preview-art" data-part="root" data-form="phone" data-look={look} aria-hidden="true"
    className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice" shapeRendering="crispEdges">
    <rect width="100" height="120" fill="var(--hub-surface-reading-solid)" />
    <rect width="100" height="22" fill="var(--hub-accent)" />
    <path d="M0 20V15H8V17H13V11H19V18H27V15H34V12H41V19H48V16H58V10H65V18H74V14H83V17H90V12H97V20Z" fill="var(--hub-surface-chrome-solid)" />
    <path d="M7 5H12V3H19V5H24V7H7ZM72 7H76V5H81V7H86V9H72Z" fill="var(--hub-text-on-chrome)" />
    <rect x="25" y="5" width="39" height="8" fill="var(--hub-surface-reading-solid)" stroke="var(--hub-line-strong)" />
    <rect x="28" y="8" width="25" height="2" fill="var(--hub-text-primary)" />
    <rect x="5" y="27" width="90" height="29" fill="var(--hub-accent-soft)" stroke="var(--hub-line-strong)" />
    <path d="M5 46H19V39H31V44H43V34H51V47H61V43H70V37H79V45H95V56H5Z" fill="var(--hub-accent)" />
    {[61,74,87].map(y=><g key={y}>
      <rect x="5" y={y} width="90" height="10" fill="var(--hub-surface-raised)" stroke="var(--hub-line-strong)" />
      <path d={`M10 ${y+2}h5v5h2v2h-9v-2h2z`} fill="var(--hub-accent)" />
      <rect x="23" y={y+2} width="26" height="2" fill="var(--hub-text-primary)" />
      <rect x="23" y={y+6} width="63" height="1" fill="var(--hub-text-secondary)" />
    </g>)}
    <rect y="102" width="100" height="18" fill="var(--hub-surface-nav-solid)" />
    {[5,29,53,77].map((x,index)=><g key={x}>
      <rect x={x} y="105" width="19" height="12" fill={index===0?'var(--hub-surface-raised)':'none'} stroke={index===0?'var(--hub-line-strong)':'none'} />
      <path d={`M${x+6} 108h7v4h-7z`} fill="var(--hub-text-primary)" />
      <rect x={x+4} y="114" width="11" height="1" fill="var(--hub-text-secondary)" />
    </g>)}
  </svg>;
}

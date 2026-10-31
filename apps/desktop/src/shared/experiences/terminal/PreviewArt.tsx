import type { LookId } from "../../theme/experiences";
import { logoSymbols } from "./BrandMark";

/** Eager shell miniatures; static geometry keeps the real art/effects out of the entry graph. */
export function PreviewArt({ look }: { look: LookId }) {
  return (
    <svg data-scope="preview-art" data-part="root" data-look={look}
      className="hub-scope-preview-art hub-part-root" viewBox="0 0 240 150" aria-hidden="true">
      <rect width="240" height="150" fill="var(--hub-bg-window)" />
      <g stroke="var(--hub-line-default)" fill="none">
        <path d="M0 19H240M43 19V150M195 19V150" />
        <rect x="50" y="133" width="138" height="10" rx="1" />
      </g>
      <svg x="5" y="5" width="8" height="8" viewBox="0 0 16 16"
        dangerouslySetInnerHTML={{ __html: logoSymbols.bird16 }} />
      {[35, 57, 79, 101, 123, 145].map((x, i) => (
        <g key={x} stroke="var(--hub-text-primary)" fill="none">
          <ellipse cx={x} cy="9" rx={i % 2 ? 3 : 4} ry="4" />
          {i % 3 === 0 && <ellipse cx={x} cy="9" rx="6" ry="1.5"
            transform={`rotate(-25 ${x} 9)`} />}
          <path d={`M${x - 2} 8h4m-3 2h2`} strokeWidth=".5" />
        </g>
      ))}
      <path d="M211 7l4 4m-1-6a3 3 0 1 1-6 0 3 3 0 0 1 6 0M226 9h4M235 7l4 4m0-4-4 4"
        stroke="var(--hub-text-secondary)" fill="none" />
      <rect x="4" y="43" width="35" height="8" rx="1" fill="var(--hub-action-primary-bg)" />
      <path d="M8 47h21" stroke="var(--hub-action-primary-fg)" />
      <path d="M6 28h26M8 37h22M8 60h25M8 71h20M8 91h24M52 28h33"
        stroke="var(--hub-text-secondary)" />
      {[43, 70, 112].map((y, i) => (
        <g key={y}>
          <path d={`M52 ${y}h4v4h-4zM61 ${y}h25m4 0h9`} fill="var(--hub-text-primary)"
            stroke="var(--hub-text-primary)" />
          <path d={`M61 ${y + 9}h${i === 1 ? 70 : 112}`} stroke="var(--hub-text-body)" />
        </g>
      ))}
      <path d="M61 84v19M66 86h30m-30 6h60m-60 6h49" stroke="var(--hub-text-secondary)" />
      <g stroke="var(--hub-text-secondary)" fill="none">
        <path
          d="M201 28h22M216 37v14m0 0-10 8m10-8 12 8M201 75h30M201 87h26M201 99h30M201 119h30" />
        <rect x="214" y="49" width="4" height="4" fill="var(--hub-text-primary)" />
      </g>
    </svg>
  );
}

export function PhonePreviewArt({ look }: { look: LookId }) {
  return (
    <svg data-scope="preview-art" data-part="root" data-look={look} data-form="phone"
      className="hub-scope-preview-art hub-part-root" viewBox="0 0 100 120" aria-hidden="true">
      <rect width="100" height="120" fill="var(--hub-bg-window)" />
      <svg x="6" y="5" width="8" height="8" viewBox="0 0 16 16"
        dangerouslySetInnerHTML={{ __html: logoSymbols.bird16 }} />
      <path d="M0 19H100M21 7h8m8 0h8m8 0h8m8 0h8m10 0h5M8 28h38"
        stroke="var(--hub-text-secondary)" />
      <rect x="6" y="55" width="88" height="17" rx="1" fill="var(--hub-action-primary-bg)" />
      {[40, 61, 82, 103].map(y => (
        <g key={y} stroke={y === 61 ? "var(--hub-action-primary-fg)" : "var(--hub-text-body)"}>
          <path d={`M11 ${y}h4m-2-2v4M23 ${y - 1}h25m-25 5h57`} fill="none" />
        </g>
      ))}
    </svg>
  );
}

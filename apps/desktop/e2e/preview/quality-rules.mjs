// Current-product quality, independent of the historical mockup's pixels and feature count.
export const QUALITY_LIMITS = Object.freeze({ layoutPx: 1, bodyContrast: 4.5, largeContrast: 3 });

export function contrastRatio(foreground, background) {
  const luminance = (rgb) => rgb.slice(0, 3).reduce((sum, value, index) => {
    const channel = value / 255;
    const linear = channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
    return sum + linear * [0.2126, 0.7152, 0.0722][index];
  }, 0);
  const first = luminance(foreground), second = luminance(background);
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
}

export function assessQuality(metrics) {
  const issues = [];
  const add = (rule, target, detail) => issues.push({ rule, target, detail });
  for (const missing of metrics.missing ?? []) add("STRUCTURE", missing, "Required visible surface missing");
  if (metrics.viewportOverflow > QUALITY_LIMITS.layoutPx) {
    add("VIEWPORT", "document", `Horizontal overflow ${metrics.viewportOverflow.toFixed(2)}px`);
  }
  if ((metrics.stageColumns ?? []).filter((width) => width > 1).length !== 1) {
    add("STAGE-GRID", "main", "Reading stage must have one column; side panels belong to their region");
  }
  for (const control of metrics.controls ?? []) {
    if (control.outside) add("CONTROL-BOUNDS", control.target, "Control extends beyond its visible region");
    if (control.covered) add("CONTROL-HIT", control.target, `Covered by ${control.covered}`);
  }
  for (const text of metrics.text ?? []) {
    if (text.fontSize < text.minimumFont) {
      add("TYPE-SIZE", text.target, `${text.fontSize}px is below the ${text.minimumFont}px role floor`);
    }
    if (text.requiresBacking && text.backingAlpha < 0.8) {
      add("READING-BACKING", text.target, "Reading text is exposed to the detailed world/image");
    }
    if (text.background !== null) {
      const ratio = contrastRatio(text.color, text.background);
      const required = text.large ? QUALITY_LIMITS.largeContrast : QUALITY_LIMITS.bodyContrast;
      if (ratio + 0.01 < required) {
        add("TEXT-CONTRAST", text.target, `${ratio.toFixed(2)}:1; needs ${required}:1`);
      }
    }
  }
  for (const paint of metrics.paint ?? []) {
    if (!paint.valid) add("PAINT-OWNER", paint.target, paint.detail);
  }
  for (const corner of metrics.corners ?? []) add("CORNER-CLIP", corner.target, corner.detail);
  for (const issue of metrics.messageRhythm?.issues ?? []) {
    add("MESSAGE-RHYTHM", issue.target, issue.detail);
  }
  const voiceRows = metrics.voiceRows ?? [];
  if (voiceRows.reduce((sum, count) => sum + count, 0) === 4 &&
    voiceRows.length === 2 && voiceRows[0] !== voiceRows[1]) {
    add("VOICE-BALANCE", "Four participant stage", `Unbalanced ${voiceRows.join('+')} rows`);
  }
  for (const shift of metrics.shifts ?? []) {
    if (Math.abs(shift.dx) > 1 || Math.abs(shift.dy) > 1) {
      add("FEEDBACK-SHIFT", shift.target, `Stable control moved ${shift.dx.toFixed(2)}, ${shift.dy.toFixed(2)}px`);
    }
  }
  return issues;
}

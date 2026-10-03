// Open Sky's outdoor voice stage (design-system 4.1 "Outdoor voice stage"; the
// mockup's `.stage__haze`): the place itself is the stage -- the world layer
// behind the shell, never a copy -- so the decoration is only the haze that
// grounds the participant cards and the glass rim of the stage's frame. The
// pack's `voiceContext: "none"` gives the stage the context column's room,
// as in the mockup's `#voice`, and while the haze is mounted it marks its
// stage sheet (`data-sky-voice-stage`, counted per sheet) so the sheet steps
// back (styles/skins/shell-sky.css). A mark, not a `:has()` rule: a sheet
// that `:has()` could select is re-styled with its whole subtree on every
// message that lands in it.

import { useLayoutEffect, useRef } from "react";

import type { DecorSlotProps } from "../../../theme/decorSlots";

/** The stage sheet's mark while a voice stage shows in it. */
const VOICE_STAGE_ATTRIBUTE = "data-sky-voice-stage";

/** How many mounted stages mark each sheet. */
const marks = new WeakMap<Element, number>();

export function VoiceStageDecor(_props: DecorSlotProps["VoiceStageDecor"]) {
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const sheet = root.current?.closest('[data-scope="shell"][data-part="stage"]') ?? null;
    if (sheet === null) return undefined;
    marks.set(sheet, (marks.get(sheet) ?? 0) + 1);
    sheet.setAttribute(VOICE_STAGE_ATTRIBUTE, "");
    return () => {
      const left = (marks.get(sheet) ?? 1) - 1;
      if (left > 0) {
        marks.set(sheet, left);
        return;
      }
      marks.delete(sheet);
      sheet.removeAttribute(VOICE_STAGE_ATTRIBUTE);
    };
  }, []);
  return <div ref={root} data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
    className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
  />;
}

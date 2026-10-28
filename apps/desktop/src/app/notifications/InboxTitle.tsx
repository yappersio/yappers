import { useLayoutEffect, useRef, useState } from "react";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

/** Shorten only an overlong name, leaving the event/action words inside the two-line title. */
export function InboxTitle({ title, actor, unread }: { title: string; actor: string; unread: boolean }) {
  const root = useRef<HTMLSpanElement>(null);
  const name = useRef<HTMLElement>(null);
  const [visibleActor, setVisibleActor] = useState(actor);
  const actorAt = title.indexOf(actor);

  useLayoutEffect(() => {
    const element = root.current, actorElement = name.current;
    if (!element || !actorElement) return;
    let alive = true;
    function fit() {
      if (!alive || !element || !actorElement || element.clientWidth === 0) return;
      const previous = actorElement.textContent;
      const lineHeight = Number.parseFloat(getComputedStyle(element).lineHeight);
      const fits = (candidate: string) => {
        actorElement.textContent = candidate;
        return element.scrollHeight <= Math.ceil(lineHeight * 2) + 1;
      };
      let candidate = actor;
      if (!fits(actor)) {
        const letters = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(actor)]
          .map((segment) => segment.segment);
        let low = 0, high = letters.length;
        while (low < high) {
          const middle = Math.ceil((low + high) / 2);
          if (fits(`${letters.slice(0, middle).join("").trimEnd()}…`)) low = middle;
          else high = middle - 1;
        }
        candidate = `${letters.slice(0, low).join("").trimEnd()}…`;
      }
      actorElement.textContent = previous;
      setVisibleActor(candidate);
    }
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    void document.fonts.ready.then(fit);
    document.fonts.addEventListener("loadingdone", fit);
    return () => { alive = false; observer.disconnect(); document.fonts.removeEventListener("loadingdone", fit); };
  }, [actor, title, unread]);

  return (
    <HubTooltip kind={actorAt >= 0 && visibleActor !== actor ? "label" : "truncation"} content={title}>
      <span ref={root} className="inbox-title" data-truncate="" data-user-text=""
        data-name-truncated={visibleActor !== actor ? "" : undefined}>
        {actorAt < 0 ? title : <>{title.slice(0, actorAt)}<strong ref={name}>{visibleActor}</strong><span className="inbox-title-event">{title.slice(actorAt + actor.length)}</span></>}
      </span>
    </HubTooltip>
  );
}

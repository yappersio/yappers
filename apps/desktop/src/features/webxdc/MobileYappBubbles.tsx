import { useLayoutEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import { dismissBubble, resumeYapp, type WebxdcRunner } from "./webxdcStore";
import { BUBBLE, drawerSwipe, bubblePress, snapBubble, type Point } from "./mobileYappGestures";

type Drag = { id: string; start: Point; origin: Point; press: ReturnType<typeof bubblePress> };

export function MobileYappBubbles({ runners, covered }: { runners: readonly WebxdcRunner[]; covered: boolean }) {
  const { messages } = useI18n();
  const area = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const swipe = useRef<Point | null>(null);
  const [positions, setPositions] = useState(new Map<string, Point>());
  const ids = runners.map((app) => app.instance.instance);
  const key = ids.join(",");
  const latest = ids.at(-1);

  function cancelDrag() {
    const current = drag.current;
    current?.press.end();
    drag.current = null;
  }

  useLayoutEffect(() => {
    const node = area.current;
    if (!node || covered || !key) return;
    const place = () => {
      const { clientWidth: width, clientHeight: height } = node;
      setPositions((old) => {
        const next = new Map<string, Point>();
        for (const id of key.split(",")) {
          const last = old.get(id);
          const x = last?.x === 0 ? 0 : width;
          const y = last?.y ?? height * 0.35;
          next.set(id, snapBubble({ x, y }, width, height, [...next.values()]));
        }
        return next;
      });
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(node);
    return () => { observer.disconnect(); cancelDrag(); };
  }, [key, covered]);

  if (covered || !latest) return null;
  return <>
    <div className="yapp-reopen-edge" aria-hidden="true"
      onPointerDown={(event) => {
        if (!event.isPrimary) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        swipe.current = { x: event.clientX, y: event.clientY };
      }}
      onPointerCancel={() => { swipe.current = null; }}
      onPointerUp={(event) => {
        if (swipe.current && drawerSwipe(swipe.current, event.clientX, event.clientY) === "open") resumeYapp(latest);
        swipe.current = null;
      }}
    />
    <div className="yapp-bubble-area" ref={area}>
      {runners.map(({ instance }) => {
        const id = instance.instance;
        const point = positions.get(id);
        if (!point) return null;
        return <button type="button" key={id} className="yapp-bubble"
          aria-label={messages.webxdc.bubble(webxdcDisplayName(instance))}
          style={{ width: BUBBLE, height: BUBBLE, transform: `translate(${point.x}px, ${point.y}px)` }}
          onContextMenu={(event) => event.preventDefault()}
          onKeyDown={(event) => { if (event.key === "Delete") dismissBubble(id); }}
          onClick={(event) => { if (event.detail === 0) resumeYapp(id); }}
          onPointerDown={(event) => {
            if (event.button !== 0 || !event.isPrimary) return;
            cancelDrag();
            event.currentTarget.setPointerCapture(event.pointerId);
            const press = bubblePress(() => { drag.current = null; dismissBubble(id); });
            drag.current = { id, origin: point, start: { x: event.clientX, y: event.clientY }, press };
          }}
          onPointerMove={(event) => {
            const current = drag.current;
            if (!current || current.id !== id) return;
            const dx = event.clientX - current.start.x;
            const dy = event.clientY - current.start.y;
            if (!current.press.move(dx, dy)) return;
            event.currentTarget.style.transform = `translate(${current.origin.x + dx}px, ${current.origin.y + dy}px)`;
          }}
          onPointerCancel={(event) => {
            cancelDrag();
            event.currentTarget.style.transform = `translate(${point.x}px, ${point.y}px)`;
          }}
          onPointerUp={(event) => {
            const current = drag.current;
            if (!current || current.id !== id || !area.current) return;
            drag.current = null;
            if (current.press.end() === "tap") { resumeYapp(id); return; }
            const others = new Map(positions);
            others.delete(id);
            const next = snapBubble({
              x: current.origin.x + event.clientX - current.start.x,
              y: current.origin.y + event.clientY - current.start.y,
            }, area.current.clientWidth, area.current.clientHeight, [...others.values()]);
            event.currentTarget.style.transform = `translate(${next.x}px, ${next.y}px)`;
            setPositions(others.set(id, next));
          }}>
          <WebxdcAppIcon icon={{ kind: "instance", instance: id, iconHash: instance.iconHash }} />
        </button>;
      })}
    </div>
  </>;
}

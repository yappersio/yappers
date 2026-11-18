import { DEFAULT_PORTAL_KIT, type PortalDirector, type PortalKit } from "../../theme/themePack";
import { CARD_ACCENT_MS } from "../../theme/experiencePickerModel";
import { tokenTime } from "../../ui/overlay/useHubFloating";
import { activePageEffects } from "../../ui/effects/ShaderLayer";
import { PageEffects, type PageEffect } from "../../ui/effects/pageEffect";

function director(plain = false): PortalDirector {
  return {
    get duration() {
      return tokenTime(document.documentElement,
        plain ? "--hub-motion-crossfade" : "--hub-motion-route");
    },
    coverAt: 0, revealAt: 0, prepare: async (_req, ctx) => {
    let effect: PageEffect | undefined, cancel = () => {};
    let transient: PageEffects | undefined;
    const cancelled = new Promise<void>(resolve => { cancel = resolve; });
    return {
      cancelled,
      cover: async () => {
        const owner = activePageEffects ?? (transient = new PageEffects(
          ctx.root.ownerDocument.getElementById("root")!, ctx.root));
        effect = owner.begin(undefined, false, plain || !!transient);
        void effect?.cancelled.then(cancel);
      },
      reveal: () => effect?.reveal() ?? Promise.resolve(),
      dispose: () => { effect?.dispose(); transient?.dispose(); },
    };
  } };
}
const sweep = director();
export const portals: PortalKit = { ...DEFAULT_PORTAL_KIT, spacePortal: sweep, quickPortal: sweep,
  handoff: sweep, peerPortal: sweep, fallbackPortal: director(true), switchAccent: async ctx => {
    const element = ctx.root.ownerDocument.createElement("div");
    element.className = "terminal-switch-accent";
    // The applied look's paper colour, including a theme override on <html>
    // (a card's own look class would otherwise win over inheritance).
    element.style.color =
      ctx.root.ownerDocument.defaultView?.getComputedStyle(ctx.root.ownerDocument.documentElement)
        .getPropertyValue("--hub-text-primary").trim() || "currentColor";
    const band = element.appendChild(ctx.root.ownerDocument.createElement("span"));
    let animation: Animation | undefined;
    return { element, play: () => {
      if (matchMedia("(prefers-reduced-transparency: reduce), (forced-colors: active)").matches)
        return [];
      animation = band.animate({ transform: ["translateX(-100%)", "translateX(100%)"] },
        { duration: CARD_ACCENT_MS, easing: "steps(6, end)", fill: "both" });
      animation.pause(); return [animation];
    }, dispose: () => { animation?.cancel(); element.remove(); } };
  } };

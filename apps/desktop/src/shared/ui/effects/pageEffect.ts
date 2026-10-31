import { tokenTime } from "../overlay/useHubFloating";
import { pageSnapshot, restoreSnapshot } from "./pageSnapshot";
import { ShaderCanvas } from "./shaderCanvas";
import "./pageEffect.css";

export type PageEffect = { reveal(): Promise<void>; dispose(): void; cancelled: Promise<void> };
export class PageEffects {
  private lifetime = new AbortController();
  private shader: ShaderCanvas | null = null;
  private current: PageEffect | null = null;
  constructor(private root: HTMLElement, private host: HTMLElement) {
    const signal = this.lifetime.signal;
    for (const event of ["blur", "resize"])
      window.addEventListener(event, this.cancel, { signal });
    document.addEventListener("visibilitychange", this.cancel, { signal });
    for (const query of ["prefers-reduced-motion: reduce", "prefers-reduced-transparency: reduce",
      "forced-colors: active"])
      matchMedia(`(${query})`).addEventListener("change", this.cancel, { signal });
  }
  get busy() { return this.current !== null; }
  cancel = () => this.current?.dispose();
  begin(target = this.root, arrival = false, plain = false): PageEffect {
    this.cancel();
    let ended = false, frame = 0, cancel = () => {};
    const cancelled = new Promise<void>(resolve => { cancel = resolve; });
    const cover = document.createElement("div"), edge = document.createElement("div");
    cover.className = "hub-dither-cover"; cover.inert = true; cover.ariaHidden = "true";
    const animations: Animation[] = [];
    const finish = (interrupted = true) => {
      if (interrupted) cancel();
      if (ended) return;
      ended = true; cancelAnimationFrame(frame);
      animations.forEach(animation => animation.cancel());
      cover.remove(); this.shader?.hide();
      if (this.current === effect) this.current = null;
    };
    const before = pageSnapshot(target);
    const effect: PageEffect = { cancelled, dispose: finish, reveal: async () => {
      await Promise.race([Promise.all([...target.querySelectorAll("img")]
        .map(image => image.decode().catch(() => undefined))), cancelled]);
      if (ended) return;
      if (this.lifetime.signal.aborted || document.hidden || !document.hasFocus() ||
          matchMedia("(prefers-reduced-transparency: reduce), (forced-colors: active)").matches)
        return finish();
      const style = getComputedStyle(this.root);
      let shader = !plain && document.documentElement.dataset.hubMotion !== "reduced" &&
        !matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (shader) {
        this.shader ??= new ShaderCanvas(this.host, this.cancel, this.lifetime.signal);
        shader = this.shader.ready();
      }
      if (shader) shader = this.shader!.upload([before.raster, pageSnapshot(target).raster],
        before.box, ["--hub-bg-window", "--hub-text-primary"]
          .map(name => style.getPropertyValue(name).trim()), arrival);
      const duration = tokenTime(this.root, shader ? arrival ? "--hub-motion-enter" :
        "--hub-motion-route" : "--dither-crossfade");
      const timing = { duration, fill: "both" as const,
        easing: shader ? style.getPropertyValue("--hub-ease-in-out").trim() : "ease-out" };
      if (shader) {
        this.host.append(this.shader!.canvas);
        const { width: w, height: h } = before.box;
        Object.assign(edge.style, { width: `${2 * w}px`, height: `${2 * h}px`,
          clipPath: "polygon(0 100%,100% 0,100% 100%)" });
        const shift = (n: number) => `translate(${n * w}px,${n * h}px)`;
        animations.push(this.shader!.canvas.animate({ opacity: [1, 1] }, timing));
        if (!arrival) animations.push(
          edge.animate({ transform: [shift(-1.075), shift(.075)] }, timing),
          before.clone.animate({ transform: [shift(1.075), shift(-.075)] }, timing));
        for (const animation of animations.slice(1)) {
          animation.pause(); animation.currentTime = 0;
        }
        const tick = () => {
          if (ended) return;
          const progress = Number(animations[0].currentTime) / duration;
          if (progress < 1) {
            // The crisp edge and raster advance together on the capped clock.
            if (this.shader!.draw(progress)) for (let i = 1; i < animations.length; i++)
              animations[i].currentTime = animations[0].currentTime;
            frame = requestAnimationFrame(tick);
          }
        };
        frame = requestAnimationFrame(tick);
      } else animations.push(cover.animate({ opacity: [1, 0] }, timing));
      await animations[0].finished.catch(() => undefined); finish(false);
    } };
    this.current = effect;
    if (this.lifetime.signal.aborted || document.hidden || !document.hasFocus()) finish();
    else if (!arrival) {
      Object.assign(cover.style, { left: `${before.box.x}px`, top: `${before.box.y}px`,
        width: `${before.box.width}px`, height: `${before.box.height}px` });
      edge.append(before.clone); cover.append(edge); this.host.append(cover);
      restoreSnapshot(before.clone);
    }
    return effect;
  }
  dispose() {
    this.cancel(); this.lifetime.abort(); this.shader?.dispose(); this.shader = null;
  }
}

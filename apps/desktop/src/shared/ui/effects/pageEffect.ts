// One shell owns the inert cover and capped canvas; nothing runs between effects.
import { tokenTime } from "../overlay/useHubFloating";
import { pageRaster, pageSnapshot, restoreSnapshot } from "./pageSnapshot";
import { ShaderCanvas } from "./shaderCanvas";
import "./pageEffect.css";

export type PageEffect = { reveal(): Promise<void>; dispose(): void; cancelled: Promise<void> };
const endedEffect = (): PageEffect => ({ reveal: async () => {}, dispose: () => {},
  cancelled: new Promise(() => {}) });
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
    if (this.lifetime.signal.aborted || document.hidden || !document.hasFocus() ||
        matchMedia("(prefers-reduced-transparency: reduce), (forced-colors: active)").matches)
      return endedEffect();
    let ended = false, frame = 0, timer = 0, cancel = () => {};
    const cancelled = new Promise<void>(resolve => { cancel = resolve; });
    const cover = document.createElement("div"), edge = document.createElement("div");
    cover.className = "hub-dither-cover"; cover.ariaHidden = "true";
    const animations: Animation[] = [];
    const finish = (interrupted = true) => {
      if (ended) return;
      if (interrupted) cancel();
      ended = true; cancelAnimationFrame(frame); clearTimeout(timer);
      animations.forEach(animation => animation.cancel());
      cover.remove(); edge.replaceChildren(); animations.length = 0; this.shader?.hide();
      if (this.current === effect) this.current = null;
    };
    const before = arrival ? null : pageSnapshot(target);
    const effect: PageEffect = { cancelled, dispose: finish, reveal: async () => {
      if (ended) return;
      await Promise.race([Promise.all([...target.querySelectorAll("img")]
        .filter(image => !image.complete && image.loading !== "lazy")
        .map(image => image.decode().catch(() => undefined))), cancelled,
        new Promise(resolve => { timer = window.setTimeout(resolve,
          tokenTime(this.root, "--hub-motion-control")); })]);
      clearTimeout(timer);
      if (ended) return;
      const { shader, after, duration, timing } = this.prepare(target, before, arrival, plain);
      if (shader) {
        this.host.append(this.shader!.canvas);
        const { width: w, height: h } = after!.box;
        // Match shaderPrograms: edge = -.15 + 2.3 * smoothstep(progress).
        Object.assign(edge.style, { width: `${2.15 * w}px`, height: `${2.15 * h}px`,
          clipPath: "polygon(0 100%,100% 0,100% 100%)" });
        const shift = (n: number) => `translate(${n * w}px,${n * h}px)`;
        animations.push(this.shader!.canvas.animate({ opacity: [1, 1] }, timing));
        if (!arrival) animations.push(
          edge.animate({ transform: [shift(-1.15), shift(0)] }, timing),
          before!.animate({ transform: [shift(1.15), shift(0)] }, timing));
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
      } else animations.push((arrival ? target : cover).animate(
        { opacity: arrival ? [0, 1] : [1, 0] }, timing));
      await animations[0].finished.catch(() => undefined); finish(false);
    } };
    this.current = effect;
    if (before) {
      edge.append(before); cover.append(edge); this.host.append(cover);
      // Scrolled once the caller's commit is done, so the copy is laid out with the new page in
      // one pass rather than forced on its own before the commit changes anything.
      queueMicrotask(() => { if (!ended) restoreSnapshot(before); });
    }
    return effect;
  }
  // Prepare both rasters before starting the capped reveal clock.
  private prepare(target: HTMLElement, old: HTMLElement | null, arrival: boolean, plain = false) {
    const style = getComputedStyle(this.root);
    let shader = !plain && document.documentElement.dataset.hubMotion !== "reduced" &&
      !matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (shader) {
      this.shader ??= new ShaderCanvas(this.host, this.cancel, this.lifetime.signal);
      shader = this.shader.ready();
    }
    const after = shader ? pageRaster(target) : null;
    if (after) shader = this.shader!.upload(
      [old ? pageRaster(old).raster : after.raster, after.raster], after.box,
      ["--hub-bg-window", "--hub-text-primary"].map(name => style.getPropertyValue(name).trim()),
      arrival);
    const duration = tokenTime(this.root, shader ? arrival ? "--hub-motion-enter" :
      "--hub-motion-route" : "--hub-motion-crossfade");
    const timing = { duration, fill: "both" as const,
      easing: shader ? style.getPropertyValue("--hub-ease-dither").trim() :
        style.getPropertyValue("--hub-ease-standard").trim() };
    return { shader, after, duration, timing };
  }
  dispose() {
    this.cancel(); this.lifetime.abort(); this.shader?.dispose(); this.shader = null;
  }
}

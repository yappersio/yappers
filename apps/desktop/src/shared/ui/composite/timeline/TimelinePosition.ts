import {
  INITIAL_STICK, PIN_THRESHOLD_PX, bottomTop, stickOnAppend, stickOnResize, stickOnScroll, stickRelease, stickToNewest,
  type ScrollMetrics, type StickState, type TailGrowth,
} from "../stickToBottom";
import { restoredTop } from "./readingPosition";

export type ReaderIntent = "up" | "down" | "either";
export type NewestAction = { kind: "jump" | "send" };

/**
 * The timeline owns the DOM offset. Measurements supply geometry, and a real
 * reader movement or explicit destination changes which point we follow.
 * A pin in an archive is a pending request for the live page. We never
 * follow the bottom of that intermediate page or mark it read.
 */
export class TimelinePosition {
  stick: StickState;
  restoring = true;
  private bottom: number | null = null;
  private newestRequest: object | null = null;
  private writerFollowing = false;
  private wheelToTop = false;

  constructor(stick = INITIAL_STICK, private archived = false) {
    this.stick = archived ? stickRelease(stick) : stick;
  }

  get atNewest() { return this.stick.pinned && !this.archived; }
  get awaitingNewest() { return this.archived && this.newestRequest !== null; }
  get followingWriter() { return this.archived && this.writerFollowing; }

  windowChanged(archived: boolean) {
    if (this.archived === archived) return;
    this.archived = archived;
    if (archived) this.release();
    else if (this.stick.pinned) this.follow();
  }

  append(growth: TailGrowth) {
    const result = stickOnAppend(this.stick, growth);
    this.stick = result.state;
    if (result.follow) this.bottom = null;
    return result.follow;
  }

  follow(request: object | null = null, writer = false) {
    this.newestRequest = request;
    this.writerFollowing = writer;
    this.stick = stickToNewest(this.stick);
    this.bottom = null;
  }

  finishNewest(request: object, attached: boolean) {
    if (this.newestRequest !== request) return false;
    if (!attached && this.followingWriter) this.newestRequest = null;
    else if (!attached) this.release();
    return true;
  }

  release() {
    this.newestRequest = null;
    this.writerFollowing = false;
    this.stick = stickRelease(this.stick);
    this.restoring = false;
  }

  noteWheel(delta: number, top: number) {
    this.wheelToTop = delta < 0 && top > 0 && top + delta <= 0.5;
  }

  /** ResizeObserver can correct the DOM before paint without publishing React state. */
  resizePinned(viewport: ScrollMetrics, intent: ReaderIntent | null) {
    if (this.atNewest && viewport.clientHeight > 0 && viewport.scrollHeight > 0) {
      if ((intent === "up" || intent === "either") &&
          viewport.scrollTop < Math.min(this.stick.lastTop, bottomTop(viewport)) - 0.5) return;
      const target = stickOnResize(this.stick, viewport);
      if (target !== null) viewport.scrollTop = target;
      this.bottom = bottomTop(viewport);
      this.stick = { ...this.stick, lastTop: viewport.scrollTop };
    }
  }

  /** Run after commits, on resize and on scroll. Only write for a changed destination. */
  reconcile(
    viewport: ScrollMetrics,
    count: number,
    readerIntent: ReaderIntent | null,
    jumping: boolean,
    drift: () => number | null,
    contentDisplacement: () => number | null = () => null,
    windowingReset = false,
    settledNewer = false,
  ): "hidden" | "moved" | "layout" {
    if (!count || !viewport.clientHeight || !viewport.scrollHeight) {
      this.restoring = true;
      return "hidden";
    }
    const end = bottomTop(viewport);
    const top = Math.min(end, Math.max(0, viewport.scrollTop));
    const previous = this.stick.lastTop;
    if (!jumping && !this.stick.pinned && end === 0 && previous > 0) {
      this.restoring = true;
      return "hidden";
    }
    // Scroll input can arrive before the virtualizer's React commit or the
    // native scroll event. Let it win in either order. A clamp is not input.
    const moved = Math.abs(top - Math.min(previous, end)) >= 0.5;
    const changed = end !== this.bottom;
    const movedUp = top < Math.min(previous, end);
    const reversed = moved && (readerIntent === "down" && movedUp || readerIntent === "up" && !movedUp);
    // An explicit destination can still get scroll events left over from the
    // previous gesture. Only fresh reader input can move a pinned timeline away.
    // Once unpinned, allow momentum to keep moving through an unchanged box.
    const input = readerIntent === null
      ? !this.stick.pinned && (top > previous || (top > 0 && !changed))
      : !reversed;
    // At the virtualization boundary WebKit can briefly clamp the old scroll box
    // during the commit, before reporting a native movement.
    const prependClamp = windowingReset && top === 0 && previous > 0 && !this.wheelToTop;
    if (top === 0) this.wheelToTop = false;
    const reader = !jumping && !this.awaitingNewest && !this.restoring && this.bottom !== null &&
      !prependClamp && moved && input;
    let target: number | null = null;
    if (reader) {
      const displacement = contentDisplacement() ?? 0;
      const correctedTop = Math.min(end, Math.max(0, top + displacement));
      if (displacement !== 0) target = correctedTop;
      // Mounting the last groups can replace the estimated end just as the
      // reader gets there. Complete that downward movement to the measured end.
      if (this.archived) this.stick = stickRelease(this.stick);
      else if (this.bottom !== null && end > this.bottom && top > previous &&
          Math.abs(this.bottom - top) <= PIN_THRESHOLD_PX) {
        this.stick = stickToNewest(this.stick);
        target = end;
      } else {
        this.stick = stickOnScroll({ ...this.stick, lastTop: previous + displacement },
          { scrollTop: correctedTop, scrollHeight: viewport.scrollHeight, clientHeight: viewport.clientHeight });
      }
    } else if (!jumping && !this.awaitingNewest) {
      if (this.restoring) {
        target = restoredTop(viewport, count, this.stick, this.atNewest ? null : drift());
        if (target === null) return "hidden";
      } else if (this.atNewest) {
        // A small trackpad step can still be inside the pin threshold. Never
        // write it back on each scroll event or the reader cannot escape.
        if (changed || moved) target = stickOnResize(this.stick, viewport);
      } else {
        const delta = drift();
        if (delta !== null) target = top + delta;
        else if (reversed || (top === 0 && previous > 0)) target = previous;
      }
    }
    this.restoring = false;
    this.bottom = end;
    if (target !== null) {
      const next = Math.min(end, Math.max(0, target));
      if (Math.abs(next - top) >= 0.5) viewport.scrollTop = next;
    }
    this.stick = { ...this.stick, lastTop: Math.max(0, Math.min(end, viewport.scrollTop)) };
    // A short last page can clamp to the live bottom without another reader movement.
    if (settledNewer && !this.archived && !jumping && end - this.stick.lastTop <= PIN_THRESHOLD_PX) {
      this.stick = stickToNewest(this.stick);
    }
    return reader || jumping ? "moved" : "layout";
  }
}

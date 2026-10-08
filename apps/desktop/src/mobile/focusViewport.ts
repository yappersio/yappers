/** Android WebView can keep visualViewport unchanged; scroll against the native IME cap. */
export function installMobileFocusFollow(): () => void {
  let first = 0;
  let second = 0;
  function reveal() {
    second = 0;
    const root = document.documentElement;
    if (root.dataset.mobileKeyboard !== "open") return;
    const focused = document.activeElement;
    if (!(focused instanceof HTMLElement) || !focused.matches('textarea,input:not([type="file"]):not([type="checkbox"]):not([type="radio"]):not([type="range"]),[contenteditable="true"]')) return;
    // The composer is fixed by the shell; HubTimeline owns the newest-message pin.
    if (focused.closest('.hub-scope-composer.hub-part-root')) return;
    const available = Number.parseFloat(root.style.getPropertyValue("--hub-mobile-viewport-height"));
    if (!Number.isFinite(available)) return;
    for (let parent = focused.parentElement; parent !== null; parent = parent.parentElement) {
      if (!/(auto|scroll)/u.test(getComputedStyle(parent).overflowY) || parent.scrollHeight <= parent.clientHeight) continue;
      const frame = parent.getBoundingClientRect();
      const box = focused.getBoundingClientRect();
      const overlay = focused.closest('.hub-scope-dialog.hub-part-content,.hub-scope-sheet.hub-part-content,.mobile-selection-sheet,.mobile-menu-sheet');
      const header = (overlay?.querySelector(':scope > header') ?? document.querySelector('.mobile-header'))?.getBoundingClientRect().bottom ?? 24;
      const top = Math.max(frame.top, header) + 12;
      const actionBar = overlay?.querySelector<HTMLElement>(':scope > footer') ?? focused.closest('form')?.querySelector<HTMLElement>('.hub-scope-settings-page.hub-part-actions');
      const bar = actionBar?.getBoundingClientRect();
      const visibleBottom = bar && bar.top > top && bar.bottom <= available + 1 ? Math.min(frame.bottom, bar.top) : frame.bottom;
      const bottom = Math.min(visibleBottom, available) - 12;
      if (box.top < top || box.bottom > bottom) {
        // Insets already animate with the keyboard. A second smooth scroll leaves the field covered meanwhile.
        parent.scrollBy({ top: box.top + box.height / 2 - (top + bottom) / 2, behavior: "auto" });
      }
      // A nested form can scroll inside a sheet whose own body also clips it.
      // Reveal through every scroll owner, without scrolling the fixed document.
    }
  }
  function schedule() {
    if (first) cancelAnimationFrame(first);
    if (second) cancelAnimationFrame(second);
    first = requestAnimationFrame(() => { first = 0; second = requestAnimationFrame(reveal); });
  }
  document.addEventListener('focusin', schedule);
  window.addEventListener('hub:mobile-viewport', schedule);
  return () => {
    if (first) cancelAnimationFrame(first);
    if (second) cancelAnimationFrame(second);
    document.removeEventListener('focusin', schedule);
    window.removeEventListener('hub:mobile-viewport', schedule);
  };
}

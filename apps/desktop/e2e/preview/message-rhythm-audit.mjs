// Serialized into preview pages; a header must not reserve an invisible row above its content,
// grouped follow-ups stay one tight line rhythm apart, and author groups keep a clear gap.
export function collectMessageRhythm() {
  const rows = [], issues = [];
  const box = node => node.getBoundingClientRect();
  const visible = node => !node.closest('[inert]') && node.checkVisibility({
    opacityProperty: true, visibilityProperty: true,
  });
  const number = value => parseFloat(value) || 0;
  const bodyOf = row => row.querySelector('.hub-scope-message-row.hub-part-main') ??
    row.querySelector(':scope > div');
  const contentBox = row => {
    const body = bodyOf(row);
    if (!body) return null;
    const parts = [...body.children].filter(node => visible(node) && box(node).height > 0);
    return parts.length ? { top: box(parts[0]).top, bottom: box(parts[parts.length - 1]).bottom } : null;
  };
  const laneOf = group => group.closest('[data-scope="timeline"][data-part="root"]') ??
    group.closest('[data-workspace-window]') ?? group.parentElement;
  // Off-screen timeline items are 96 px content-visibility placeholders; measure rhythm only in
  // the visible window, where the boxes are real.
  const onScreen = node => {
    const viewport = node.closest('[data-scope="timeline"][data-part="viewport"]');
    if (!viewport) return true;
    const a = box(node), b = box(viewport);
    return a.bottom > b.top && a.top < b.bottom;
  };
  let previous = null;
  const groups = document.querySelectorAll('[data-scope="message-group"][data-part="group"]');
  for (const group of groups) {
    if (!visible(group)) continue;
    const header = group.querySelector('.hub-scope-message-group.hub-part-header,' +
      '.mobile-chat-author-line');
    const author = header?.querySelector('.hub-part-author,.mobile-chat-author');
    const list = group.querySelector('.hub-scope-message-group.hub-part-rows,.mobile-chat-rows');
    const first = list?.querySelector('[data-scope="message-row"][data-part="row"]');
    if (!header || !first || !author) continue;
    const measured = first.closest('.mobile-message-measure');
    if (measured && measured.dataset.index !== '0') continue;
    const main = first.querySelector('.hub-scope-message-row.hub-part-main') ??
      first.querySelector(':scope > div');
    const content = main && [...main.children].find(node => visible(node) && box(node).height > 0);
    if (!content) continue;
    const css = getComputedStyle(header), rowCss = getComputedStyle(first);
    const margin = number(css.marginBottom), padding = number(rowCss.paddingTop);
    const gap = box(content).top - box(header).bottom;
    const compact = number(getComputedStyle(group).getPropertyValue('--hub-space-0-5'));
    const contents = [...list.querySelectorAll('[data-scope="message-row"][data-part="row"]')]
      .filter(row => visible(row)).map(contentBox).filter(Boolean);
    const follow = [];
    if (onScreen(group)) {
      for (let index = 1; index < contents.length; index += 1) {
        follow.push(+(contents[index].top - contents[index - 1].bottom).toFixed(2));
      }
    }
    const sample = { author: author.textContent, gap, margin, padding,
      trackGap: box(first).top - box(header).bottom - margin, follow };
    const fail = detail => issues.push({ target: sample.author, detail });
    const lane = laneOf(group), onScreenGroup = onScreen(group);
    if (onScreenGroup && previous?.lane === lane && previous.bottom !== null) {
      sample.authorGap = +(box(header).top - previous.bottom).toFixed(2);
      if (sample.authorGap >= 0 && sample.authorGap < 6) {
        fail(`Author group gap ${sample.authorGap.toFixed(2)}px`);
      }
    }
    previous = onScreenGroup
      ? { lane, bottom: contents.length ? contents[contents.length - 1].bottom : null }
      : null;
    rows.push(sample);
    const slot = group.querySelector('.hub-scope-message-group.hub-part-avatar');
    const face = slot?.querySelector('.hub-scope-avatar.hub-part-root');
    if (face && (box(face).width > box(slot).width + 1 ||
      box(face).height > box(slot).height + 1)) {
      fail('Avatar escapes its message slot');
    }
    if (Math.abs(sample.trackGap) > 1) fail(`Header track adds ${sample.trackGap.toFixed(2)}px`);
    if (margin > compact + 1 || padding > 1 || gap > margin + padding + 1) {
      fail(`First content gap ${gap.toFixed(2)}px (margin ${margin}, padding ${padding})`);
    }
    for (const followGap of follow) {
      if (followGap > 5 || followGap < -2) {
        fail(`Follow-up gap ${followGap.toFixed(2)}px between grouped messages`);
      }
    }
    for (const row of list.querySelectorAll('[data-scope="message-row"][data-part="row"]')) {
      const body = bodyOf(row);
      if (!body) continue;
      if (row.matches('.mobile-chat-row') && number(getComputedStyle(row).minBlockSize) > 0) {
        fail('Artificial minimum height on a message article');
      }
      const feedbacks = body.querySelectorAll('.hub-scope-attachment-card.hub-part-message:empty');
      for (const feedback of feedbacks) {
        if (box(feedback).height > 1) fail('Empty attachment feedback reserves height');
      }
      const parts = [...body.children].filter(visible);
      if (parts.length > 1 && parts.some(node => box(node).height === 0)) {
        fail('Empty content slot reserves a grid gap');
      }
      for (const node of row.querySelectorAll('.hub-scope-message-markup.hub-part-paragraph,' +
        '.hub-scope-message-row.hub-part-attachments,.hub-scope-reactions.hub-part-root')) {
        const a = box(row), b = box(node);
        if (b.width && (b.left < a.left - 1 || b.right > a.right + 1)) {
          fail('Message content escapes its row');
        }
      }
    }
  }
  return { rows, issues };
}

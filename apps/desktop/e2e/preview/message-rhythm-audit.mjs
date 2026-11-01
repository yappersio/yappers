// Serialized into preview pages; a header must not reserve an invisible row above its content.
export function collectMessageRhythm() {
  const rows = [], issues = [];
  const box = node => node.getBoundingClientRect();
  const visible = node => !node.closest('[inert]') && node.checkVisibility({
    opacityProperty: true, visibilityProperty: true,
  });
  const number = value => parseFloat(value) || 0;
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
    const sample = { author: author.textContent, gap, margin, padding,
      trackGap: box(first).top - box(header).bottom - margin };
    rows.push(sample);
    const fail = detail => issues.push({ target: sample.author, detail });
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
    for (const row of list.querySelectorAll('[data-scope="message-row"][data-part="row"]')) {
      const body = row.querySelector('.hub-scope-message-row.hub-part-main') ??
        row.querySelector(':scope > div');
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

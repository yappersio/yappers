import assert from "node:assert/strict";

// Runs in the page so the audit measures the rendered CSS, including phone touch targets.
function readGeometry() {
  const select = (scope, part) => `[data-scope="${scope}"][data-part="${part}"]`;
  const visible = (element) => element.checkVisibility();
  const zoom = Number(getComputedStyle(document.documentElement).zoom);
  const box = (element, pseudo) => {
    const bounds = element.getBoundingClientRect();
    const rect = { x: bounds.x / zoom, y: bounds.y / zoom,
      width: bounds.width / zoom, height: bounds.height / zoom };
    if (!pseudo) return { x: rect.x, y: rect.y, w: rect.width, h: rect.height };
    const css = getComputedStyle(element, pseudo);
    const length = (value, size) => value.endsWith("%")
      ? parseFloat(value) * size / 100 : parseFloat(value);
    return {
      x: rect.x + length(css.left, rect.width) + parseFloat(css.marginLeft),
      y: rect.y + length(css.top, rect.height) + parseFloat(css.marginTop),
      w: parseFloat(css.width), h: parseFloat(css.height),
      stroke: parseFloat(css.borderLeftWidth), content: css.content,
      bottomStroke: parseFloat(css.borderBottomWidth),
      rightStroke: parseFloat(css.borderRightWidth),
      radius: parseFloat(css.borderBottomRightRadius),
    };
  };
  return [...document.querySelectorAll(select("channel-list", "root"))]
    .filter(visible).map((list) => {
      const sections = [...list.querySelectorAll(select("channel-list", "category"))];
      return sections.map((section) => ({
        open: section.querySelector(select("disclosure", "root")).dataset.state === "open",
        track: box(section, "::before"),
        terminal: getComputedStyle(section, "::after").content,
        stations: [...section.querySelectorAll(
          `${select("channel-row", "link")}, ${select("voice-channel", "row")}`,
        )].filter(visible).map((row) => ({
          name: row.textContent.trim(), row: box(row),
          stop: box(row, row.dataset.scope === "channel-row" ? "::before" : "::after"),
        })),
        rosters: [...section.querySelectorAll(select("voice-channel", "participants"))]
          .filter(visible).map((roster) => ({
            branch: box(roster, "::before"),
            channel: box(roster.previousElementSibling),
            next: roster.parentElement.nextElementSibling
              ? box(roster.parentElement.nextElementSibling) : null,
            avatars: [...roster.querySelectorAll(select("avatar", "root"))].map((avatar) => {
              const row = avatar.parentElement;
              const connector = row.querySelector(select("voice-participant", "branch"));
              // A speaking change mid-capture leaves the connector's opacity transition running;
              // the audit judges the state it settles in, not a frame of the fade.
              for (const animation of connector.getAnimations()) {
                if (animation instanceof CSSTransition) animation.finish();
              }
              const ring = avatar.querySelector(select("avatar", "ring"));
              const spreads = [...getComputedStyle(ring).boxShadow.matchAll(/(-?[\d.]+)px/g)]
                .filter((_, index) => index % 4 === 3).map((match) => Number(match[1]));
              return { box: box(avatar), row: box(row), speaking: row.dataset.speaking === "true",
                connector: box(connector), opacity: Number(getComputedStyle(connector).opacity),
                ring: box(ring), ringSpread: Math.max(...spreads) };
            }),
          })),
      }));
    });
}

function auditRoster({ branch, channel, next, avatars }, track, terminal, near, intersects) {
  const mainX = track.x + track.w - track.rightStroke / 2;
  near(branch.x, mainX, "loop joins centre of near main stroke");
  for (const segment of [branch, ...avatars.map((avatar) => avatar.connector)]) {
    assert.ok(segment.x >= mainX - 0.5, "rail extends past the main stroke on the far side");
  }
  if (!next) assert.equal(terminal, "none", "loop return has no terminal stub");
  near(branch.y, channel.y + channel.h / 2, "loop joins voice station");
  assert.deepEqual([branch.bottomStroke, branch.rightStroke, branch.radius], [2, 2, 10]);
  for (const value of [branch.x, branch.y, branch.w, branch.h]) {
    assert.ok(Math.abs(value - Math.round(value)) < 0.01, "loop uses whole pixels");
  }
  const end = branch.y + branch.h;
  assert.ok(end - 1 <= track.y + track.h + 0.5, "loop return must reach main track");
  assert.ok(end > avatars.at(-1).box.y + avatars.at(-1).box.h, "loop passes last avatar");
  if (next) assert.ok(end <= next.y, "loop returns before next channel");
  for (const [index, avatar] of avatars.entries()) {
    const { box, row, speaking, connector, opacity, ring, ringSpread } = avatar;
    assert.ok(!intersects(box, track) && !intersects(box, branch), "Avatar intersects rail");
    near(box.y + box.h / 2, row.y + row.h / 2, "avatar centred in row");
    if (index) near(box.y - avatars[index - 1].box.y, 28, "even avatar spacing");
    if (!speaking) {
      assert.equal(opacity, 0, "silent avatar has no connector");
      assert.equal(connector.w, 0, "silent connector is closed");
      continue;
    }
    // Open, at the branch line's own strength (0.55 since 0.0.1 test #96), never closed.
    assert.ok(opacity > 0, "speaking connector is open");
    for (const value of [connector.x, connector.y, connector.w, connector.h]) {
      assert.ok(Math.abs(value - Math.round(value)) < 0.01, "connector uses whole pixels");
    }
    near(connector.x, branch.x + branch.w - branch.rightStroke / 2, "connector joins loop");
    near(connector.x + connector.w, ring.x - ringSpread, "connector touches speaking ring");
    near(connector.y + connector.h / 2, box.y + box.h / 2, "connector meets ring centre");
    assert.ok(!intersects(connector, box), "connector must not cross avatar");
    for (const other of avatars.filter((_, i) => i !== index)) {
      assert.ok(!intersects(connector, { x: other.box.x - other.ringSpread,
        y: other.box.y - other.ringSpread, w: other.box.w + 2 * other.ringSpread,
        h: other.box.h + 2 * other.ringSpread }), "connector touches another avatar");
    }
  }
}

export async function auditNightLines(page) {
  await page.locator('.hub-scope-voice-participant.hub-part-branch').evaluateAll((elements) =>
    Promise.allSettled(elements.flatMap((element) => element.getAnimations())
      .map((animation) => animation.finished)));
  const lists = await page.evaluate(readGeometry);
  assert.ok(lists.length, "Night channel list must be visible");
  const near = (a, b, label) => assert.ok(Math.abs(a - b) <= 0.5, `${label}: ${a} / ${b}`);
  const intersects = (a, b) => a.x < b.x + b.w && a.x + a.w > b.x
    && a.y < b.y + b.h && a.y + a.h > b.y;
  for (const sections of lists) {
    for (const [index, { track, terminal, open, stations: stops, rosters }] of sections.entries()) {
      assert.notEqual(track.content, "none", "A section must own its track");
      if (index === sections.length - 1 && !open) {
        assert.notEqual(terminal, "none", "folded final category keeps its terminal");
      }
      const centre = track.x + track.w / 2;
      if (index) {
        const previous = sections[index - 1].track;
        near(previous.y + previous.h, track.y, "category join");
        near(previous.x + previous.w / 2, centre, "category alignment");
      }
      for (const { name, row, stop } of stops) {
        near(stop.x + stop.w / 2, centre, `${name}: station on track`);
        near(stop.y + stop.h / 2, row.y + row.h / 2, `${name}: row centre`);
        assert.ok(stop.y + stop.h / 2 >= track.y
          && stop.y + stop.h / 2 <= track.y + track.h + 0.5, `${name}: track coverage`);
        assert.deepEqual([stop.w, stop.h, stop.stroke], [12, 12, 2], `${name}: uniform station`);
        for (const value of [stop.x, stop.y, track.x, track.y, track.w]) {
          assert.ok(Math.abs(value - Math.round(value)) < 0.01,
            `${name}: fractional pixel ${value}`);
        }
      }
      for (const roster of rosters) {
        auditRoster(roster, track, terminal, near, intersects);
      }
    }
  }
}

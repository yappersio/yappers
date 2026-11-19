// MIT License. Copyright (c) 2026 Yappers contributors.

import assert from "node:assert/strict";
import test from "node:test";

import {
  createAdd,
  createCheck,
  createRemove,
  initialState,
  reduce,
  updateSender,
  visibleItems,
} from "../checklist/logic.js";
import { loadApp, nodeText } from "./dom.mjs";
import { applyDeliveries, FakePeer, reverse } from "./host.mjs";

const ada = { addr: "ada", name: "Ada" };
const emre = { addr: "emre", name: "Emre" };

function operations() {
  const first = createAdd("Book the community room", ada, 1_000);
  const second = createAdd("Bring the projector", emre, 1_001);
  const check = createCheck(first.id, true, ada, 1_002);
  const remove = createRemove(second.id, emre, 1_003);
  return { first, second, check, remove };
}

test("two peers converge whatever the delivery order", () => {
  const { first, second, check, remove } = operations();
  const deliveries = [
    { payload: first, from: ada },
    { payload: second, from: emre },
    { payload: check, from: ada },
    { payload: remove, from: emre },
  ];
  const left = applyDeliveries(reduce, initialState(), deliveries);
  const right = applyDeliveries(reduce, initialState(), reverse(deliveries));
  assert.deepEqual(visibleItems(left), visibleItems(right));
  assert.equal(visibleItems(left).length, 1);
  assert.equal(visibleItems(left)[0].text, "Book the community room");
  assert.equal(visibleItems(left)[0].checked, true);
});

test("a remove before its add stays removed, and a check before its add is kept", () => {
  const { first, second, check, remove } = operations();
  const before = [
    { payload: remove, from: emre },
    { payload: check, from: ada },
    { payload: second, from: emre },
    { payload: first, from: ada },
  ];
  const state = applyDeliveries(reduce, initialState(), before);
  const items = visibleItems(state);
  assert.equal(items.length, 1);
  assert.equal(items[0].id, first.id);
  assert.equal(items[0].checked, true);
});

test("duplicate delivery changes nothing", () => {
  const { first, check } = operations();
  const deliveries = [
    { payload: first, from: ada },
    { payload: check, from: ada },
  ];
  const once = applyDeliveries(reduce, initialState(), deliveries);
  const twice = applyDeliveries(reduce, initialState(), [...deliveries, ...deliveries]);
  assert.deepEqual(visibleItems(once), visibleItems(twice));
});

test("the host sender wins over the payload's own by field", () => {
  const payload = {
    v: 1,
    kind: "add",
    id: "item-1",
    text: "A claim",
    by: "forged",
    byName: "Ada",
    at: 10,
    op: "op-1",
  };
  const update = {
    payload,
    yappers: { sender: { addr: "verified-ada" } },
    info: {},
  };
  const sender = updateSender(update);
  assert.equal(sender.addr, "verified-ada");
  const state = reduce(initialState(), update);
  assert.equal(visibleItems(state)[0].addedBy, "Ada");
  const unverified = reduce(initialState(), { payload, info: {} });
  assert.equal(visibleItems(unverified)[0].addedBy, "Ada");
});

test("an item carries the verified adder and checker addresses, not the claimed name", () => {
  const add = {
    v: 1,
    kind: "add",
    id: "item-1",
    text: "A claim",
    by: "forged",
    byName: "Ada",
    at: 10,
    op: "op-1",
  };
  const check = {
    v: 1,
    kind: "check",
    id: "item-1",
    checked: true,
    by: "forged",
    byName: "Ada",
    at: 11,
    op: "op-2",
  };
  let state = reduce(initialState(), {
    payload: add,
    yappers: { sender: { addr: "mallory-verified" } },
    info: {},
  });
  state = reduce(state, {
    payload: check,
    yappers: { sender: { addr: "mallory-verified" } },
    info: {},
  });
  const [item] = visibleItems(state);
  assert.equal(item.addedByAddr, "mallory-verified");
  assert.equal(item.checkedByAddr, "mallory-verified");
});

test("the app shows the verified address beside a claimed name", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../checklist/app.js", host);
  const mallory = { addr: "mallory0123456789", name: "Ada" };
  host.receive(createAdd("A claim", mallory, 1_000), mallory, { sequence: 1 });
  app.flushFrames();
  const row = app.document.getElementById("list").children[0];
  assert.match(nodeText(row.children[1]), /Ada \(mallory0\)/);
  app.restore();
});

test("the fake peer host delivers the same operation set in two orders", () => {
  const left = new FakePeer("ada", "Ada");
  const right = new FakePeer("emre", "Emre");
  let leftState = initialState();
  let rightState = initialState();
  left.setUpdateListener((update) => {
    leftState = reduce(leftState, update);
  });
  right.setUpdateListener((update) => {
    rightState = reduce(rightState, update);
  });

  const first = createAdd("One", ada, 1_000);
  const second = createAdd("Two", emre, 1_001);
  const deliveries = [
    { payload: first, from: ada },
    { payload: second, from: emre },
  ];
  for (const delivery of deliveries) {
    left.receive(delivery.payload, delivery.from);
  }
  for (const delivery of [...deliveries].reverse()) {
    right.receive(delivery.payload, delivery.from);
  }
  assert.deepEqual(visibleItems(leftState), visibleItems(rightState));
});

test("a refused send leaves no local item and keeps the text", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../checklist/app.js", host);
  host.sendUpdate = () => {
    throw new Error("webxdc sendUpdate queue is full");
  };
  const input = app.document.getElementById("new-item");
  input.value = "Not sent";
  app.document.getElementById("add-form").emit("submit", { preventDefault() {} });
  app.flushFrames();
  assert.equal(app.document.getElementById("list").children.length, 0);
  assert.equal(input.value, "Not sent");
  assert.equal(
    app.document.getElementById("status").textContent,
    "That change could not be sent. Try again.",
  );
  app.restore();
});

test("ten thousand adds replay in linear time", () => {
  const start = performance.now();
  let state = initialState();
  for (let index = 0; index < 10_000; index += 1) {
    const payload = createAdd(`Item ${index}`, ada, 1_000 + index);
    state = reduce(state, { payload, yappers: { sender: { addr: ada.addr } } });
  }
  const elapsed = performance.now() - start;
  assert.equal(Object.keys(state.items).length, 10_000);
  assert.ok(elapsed < 2_000, `10,000 adds took ${elapsed.toFixed(0)} ms`);
});

test("the app paints a replay once, not once per update", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../checklist/app.js", host);
  const list = app.document.getElementById("list");
  let paints = 0;
  const paint = list.replaceChildren.bind(list);
  list.replaceChildren = (...children) => {
    paints += 1;
    paint(...children);
  };
  for (let index = 0; index < 200; index += 1) {
    const payload = createAdd(`Item ${index}`, ada, 1_000 + index);
    host.receive(payload, ada, { sequence: index + 1 });
  }
  app.flushFrames();
  assert.equal(list.children.length, 200);
  assert.ok(paints <= 1, `the replay painted ${paints} times`);
  app.restore();
});

test("the app keeps an earlier update that arrives after a newer one from the same sender", async () => {
  const host = new FakePeer("peer", "Peer");
  const app = await loadApp("../checklist/app.js", host);
  const first = createAdd("First", ada, 1_000);
  const second = createAdd("Second", ada, 1_001);
  // Ada authored sequence 1 then 2, but one peer receives 2 first.
  host.receive(second, ada, { sequence: 2 });
  host.receive(first, ada, { sequence: 1 });
  app.flushFrames();
  const list = app.document.getElementById("list");
  assert.equal(list.children.length, 2, "both updates must survive");
  assert.match(nodeText(list), /First/);
  assert.match(nodeText(list), /Second/);
  app.restore();
});

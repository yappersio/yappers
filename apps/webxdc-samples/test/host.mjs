// MIT License. Copyright (c) 2026 Yappers contributors.
//
// A fake two-peer webxdc host for the Node convergence tests. It models only
// what the apps read: selfAddr, selfName, yappers.canWrite, sendUpdate,
// setUpdateListener and the host-verified sender/sequence metadata.

export function makeUpdate(payload, sender, sequence, seen = []) {
  return {
    payload,
    yappers: {
      sender: { addr: sender.addr, device: "test-device" },
      sequence,
      seen,
    },
    info: {
      serial: sequence,
      max_serial: sequence,
      document: "",
      summary: "",
      deletion: false,
    },
  };
}

export class FakePeer {
  constructor(addr, name, { canWrite = true } = {}) {
    this.selfAddr = addr;
    this.selfName = name;
    this.canWrite = canWrite;
    this.yappers = { api: 1, context: "dm", canWrite };
    this.listeners = [];
    this.sent = [];
    this.sequence = 0;
  }

  sendUpdate(payload) {
    this.sent.push(payload);
  }

  setUpdateListener(callback) {
    this.listeners.push(callback);
    return Promise.resolve();
  }

  // What the host does for this receiver: one arrival-order sequence, verified
  // sender metadata, one callback call. A test may pass the author's own
  // sequence instead, to deliver one sender's updates out of order.
  receive(payload, sender, { sequence, seen } = {}) {
    this.sequence += 1;
    const update = makeUpdate(
      payload,
      sender,
      sequence ?? this.sequence,
      seen ?? [],
    );
    for (const listener of this.listeners) listener(update);
    return update;
  }
}

export function applyDeliveries(reduce, initialState, deliveries) {
  // The engines update their state in place; each peer starts from its own copy.
  let state = structuredClone(initialState);
  for (const delivery of deliveries) {
    const update = makeUpdate(delivery.payload, delivery.from, delivery.index ?? 0);
    state = reduce(state, update);
  }
  return state;
}

export function reverse(deliveries) {
  return deliveries
    .map((delivery, index) => ({ ...delivery, index }))
    .reverse();
}

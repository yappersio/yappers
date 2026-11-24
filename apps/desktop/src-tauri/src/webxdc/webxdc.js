// The host's webxdc API (note 33, S2). The dynamic prelude runs first and
// leaves `window.__WEBXDC_INITIAL__`; this file installs the standard surface,
// the read-only `webxdc.yappers` extension and the encrypted-storage shim.
// Nothing here talks to the network: every message goes to wry's one bridge.

(function () {
  "use strict";

  var initial = window.__WEBXDC_INITIAL__;
  if (!initial) return;

  var encoder = new TextEncoder();

  function byteLength(value) {
    return encoder.encode(value).length;
  }

  function post(message) {
    var text = JSON.stringify(message);
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(text);
    }
  }

  function quotaBytes(data) {
    var total = 0;
    for (var key in data) {
      if (Object.prototype.hasOwnProperty.call(data, key)) {
        total += byteLength(key) + byteLength(data[key]);
      }
    }
    return total;
  }

  function makeShim(seed, persisted) {
    var data = Object.create(null);
    for (var seedKey in seed) {
      if (Object.prototype.hasOwnProperty.call(seed, seedKey)) {
        data[seedKey] = String(seed[seedKey]);
      }
    }
    function keys() {
      return Object.keys(data);
    }
    function changed(message) {
      if (persisted) post(message);
    }
    return {
      get length() {
        return keys().length;
      },
      key: function (index) {
        var list = keys();
        var position = Number(index);
        if (!Number.isInteger(position) || position < 0 || position >= list.length) {
          return null;
        }
        return list[position];
      },
      getItem: function (key) {
        key = String(key);
        return Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null;
      },
      setItem: function (key, value) {
        key = String(key);
        value = String(value);
        if (byteLength(key) > 256 || byteLength(value) > 65536) {
          throw new Error("webxdc storage entry exceeds its size limit");
        }
        var next = Object.create(null);
        for (var existing in data) {
          if (Object.prototype.hasOwnProperty.call(data, existing)) {
            next[existing] = data[existing];
          }
        }
        next[key] = value;
        if (quotaBytes(next) > initial.storageQuotaBytes) {
          throw new Error("webxdc storage quota exceeded");
        }
        data = next;
        changed({ type: "storage", op: "set", key: key, value: value });
      },
      removeItem: function (key) {
        key = String(key);
        if (!Object.prototype.hasOwnProperty.call(data, key)) return;
        delete data[key];
        changed({ type: "storage", op: "delete", key: key });
      },
      clear: function () {
        data = Object.create(null);
        changed({ type: "storage", op: "clear" });
      }
    };
  }

  var localStorageShim = makeShim(initial.local || Object.create(null), true);
  var sessionStorageShim = makeShim(Object.create(null), false);

  function installStorage(name, value) {
    try {
      Object.defineProperty(window, name, {
        configurable: false,
        enumerable: true,
        value: value
      });
    } catch (_) {
      try {
        Object.defineProperty(Window.prototype, name, {
          configurable: true,
          enumerable: true,
          value: value
        });
      } catch (_) {}
    }
  }

  installStorage("localStorage", localStorageShim);
  installStorage("sessionStorage", sessionStorageShim);

  // Every accepted update is a log entry, so a burst queues in order instead
  // of overwriting. The queue is bounded, and its pace matches the host's
  // token bucket (20 at once, then one a second) with a little timer headroom,
  // so the host never rate-drops an update the page already accepted.
  var MAX_QUEUED_UPDATES = 200;
  var MAX_QUEUED_BYTES = 2 * 1024 * 1024;
  var SEND_BURST = 20;
  var SEND_SPACING_MS = 1100;
  var queued = [];
  var queuedBytes = 0;
  var tokens = SEND_BURST;
  var tokenTime = Date.now();
  var timer = null;

  function refillTokens(now) {
    if (tokens >= SEND_BURST) {
      tokenTime = now;
      return;
    }
    var gained = Math.floor((now - tokenTime) / SEND_SPACING_MS);
    if (gained <= 0) return;
    tokens = Math.min(SEND_BURST, tokens + gained);
    tokenTime += gained * SEND_SPACING_MS;
  }

  function pump() {
    timer = null;
    var now = Date.now();
    refillTokens(now);
    while (queued.length > 0 && tokens >= 1) {
      tokens -= 1;
      var entry = queued.shift();
      queuedBytes -= entry.bytes;
      post({
        type: "send-update",
        payload: entry.payload,
        summary: entry.summary
      });
    }
    if (queued.length > 0) {
      timer = setTimeout(
        pump,
        Math.max(0, tokenTime + SEND_SPACING_MS - Date.now())
      );
    }
  }

  function sendUpdate(update, description) {
    if (!initial.canWrite) return;
    var text;
    try {
      text = JSON.stringify(update);
    } catch (_) {
      throw new Error("webxdc update is not JSON serializable");
    }
    if (typeof text !== "string") {
      throw new Error("webxdc update is not JSON serializable");
    }
    if (byteLength(text) > 16000) {
      throw new Error("webxdc update exceeds sendUpdateMaxSize");
    }
    var summary = typeof description === "string" ? description.slice(0, 1000) : "";
    var entry = {
      payload: JSON.parse(text),
      summary: summary,
      bytes: byteLength(text) + byteLength(summary)
    };
    if (
      queued.length >= MAX_QUEUED_UPDATES ||
      queuedBytes + entry.bytes > MAX_QUEUED_BYTES
    ) {
      throw new Error("webxdc sendUpdate queue is full");
    }
    queued.push(entry);
    queuedBytes += entry.bytes;
    if (timer === null) pump();
  }

  // Every update this page has received, in host serial order. The host
  // delivers nothing until the app's first `setUpdateListener(listener,
  // serial)`, then the stored updates after `serial` (standard webxdc; 0, the
  // default, is all) and every live one after them: an app that keeps its own
  // snapshot in storage passes its newest applied serial and gets only the
  // tail, one that keeps none rebuilds from 0. A later `setUpdateListener`
  // replays from what this page received.
  var received = [];
  var replayAsked = false;
  var latestReceived = 0;
  var listener = null;
  var listenerGeneration = 0;
  var flushing = false;
  // The newest serial handed to the listener. A serial at or below it is never
  // handed again, so a snapshot row and its live delivery apply once.
  var highestDelivered = 0;

  function serialOf(update) {
    return update && typeof update.serial === "number" ? update.serial : 0;
  }

  function remember(update) {
    var serial = serialOf(update);
    if (serial <= latestReceived) return false;
    latestReceived = serial;
    received.push(update);
    return true;
  }

  function deliver(update) {
    var serial = serialOf(update);
    if (listener === null || serial <= highestDelivered) return;
    highestDelivered = serial;
    try {
      listener(update);
    } catch (_) {}
  }

  function setUpdateListener(callback, serial) {
    if (typeof callback !== "function") {
      throw new TypeError("webxdc.setUpdateListener needs a function");
    }
    var start = Number(serial);
    listener = callback;
    highestDelivered = Number.isInteger(start) && start > 0 ? start : 0;
    if (!replayAsked) {
      replayAsked = true;
      post({ type: "replay", after: highestDelivered });
    }
    listenerGeneration += 1;
    var generation = listenerGeneration;
    flushing = true;
    setTimeout(function () {
      if (generation !== listenerGeneration) return;
      // A live update that arrives before this runs is remembered and handed
      // here, after every older one.
      for (var index = 0; index < received.length; index += 1) {
        deliver(received[index]);
      }
      flushing = false;
    }, 0);
    return Promise.resolve();
  }

  function receiveUpdate(update) {
    if (!remember(update)) return;
    if (!flushing) deliver(update);
  }

  // Realtime (note 33, S7): one channel at a time, joined on the first call.
  // Frames are bytes, at most 128,000 each; the host drops what it cannot
  // send or deliver at once, and nothing is kept for later.
  var REALTIME_MAX_BYTES = 128000;
  var realtimeChannel = null;
  var realtimeListener = null;

  function toBase64(bytes) {
    var text = "";
    for (var index = 0; index < bytes.length; index += 0x8000) {
      text += String.fromCharCode.apply(null, bytes.subarray(index, index + 0x8000));
    }
    return btoa(text);
  }

  function fromBase64(data) {
    var text = atob(data);
    var bytes = new Uint8Array(text.length);
    for (var index = 0; index < text.length; index += 1) {
      bytes[index] = text.charCodeAt(index);
    }
    return bytes;
  }

  // The channel's `joined` (a Yappers addition) settles once the host
  // answered the join: it resolves when the channel is live, and rejects
  // with a `RealtimeRefused` error whose `reason` says why not --
  // "unsupported" (a group text channel's app has no live session),
  // "busy" (this device is in a call), "full" (the live session is at its
  // capacity) or "unavailable" (no network, a locked chat). A refused
  // channel is left; joining again may be tried later.
  var REALTIME_REASONS = ["unsupported", "busy", "full", "unavailable"];
  var realtimeSettle = null;

  function joinRealtimeChannel() {
    if (realtimeChannel !== null) {
      throw new Error("webxdc realtime channel is already joined");
    }
    var left = false;
    var settle = null;
    var joined = new Promise(function (resolve, reject) {
      settle = { resolve: resolve, reject: reject };
    });
    // An app that never awaits `joined` must not see an unhandled rejection.
    joined.catch(function () {});
    function leaveChannel() {
      left = true;
      if (realtimeChannel === channel) {
        realtimeChannel = null;
        realtimeListener = null;
        realtimeSettle = null;
      }
    }
    var channel = {
      joined: joined,
      setListener: function (listener) {
        if (left) return;
        realtimeListener = typeof listener === "function" ? listener : null;
      },
      send: function (data) {
        if (left) throw new Error("webxdc realtime channel was left");
        if (!(data instanceof Uint8Array)) {
          throw new TypeError("webxdc realtime data must be a Uint8Array");
        }
        if (data.length > REALTIME_MAX_BYTES) {
          throw new Error("webxdc realtime data exceeds 128000 bytes");
        }
        post({ type: "realtime-send", data: toBase64(data) });
      },
      leave: function () {
        if (left) return;
        leaveChannel();
        post({ type: "realtime-leave" });
      }
    };
    channel = Object.freeze(channel);
    realtimeChannel = channel;
    realtimeSettle = function (reason) {
      realtimeSettle = null;
      if (reason === null) {
        settle.resolve();
        return;
      }
      leaveChannel();
      var error = new Error("webxdc realtime channel refused: " + reason);
      error.name = "RealtimeRefused";
      error.reason = reason;
      settle.reject(error);
    };
    post({ type: "realtime-join" });
    return channel;
  }

  // The host's answer to the join: null when live, else a refusal reason.
  function realtimeJoined(reason) {
    if (realtimeSettle === null) return;
    var known = reason === null || REALTIME_REASONS.indexOf(reason) >= 0;
    realtimeSettle(known ? reason : "unavailable");
  }

  function receiveRealtime(data) {
    if (realtimeChannel === null || realtimeListener === null) return;
    var bytes;
    try {
      bytes = fromBase64(String(data));
    } catch (_) {
      return;
    }
    try {
      realtimeListener(bytes);
    } catch (_) {}
  }

  var api = {
    selfAddr: initial.selfAddr,
    selfName: initial.selfName,
    sendUpdate: sendUpdate,
    setUpdateListener: setUpdateListener,
    sendUpdateInterval: 1000,
    sendUpdateMaxSize: 16000,
    joinRealtimeChannel: joinRealtimeChannel
  };
  api.yappers = Object.freeze({
    api: initial.api,
    context: initial.context,
    canWrite: Boolean(initial.canWrite),
    ledger: Boolean(initial.ledger)
  });

  try {
    Object.defineProperty(window, "webxdc", {
      configurable: false,
      enumerable: true,
      writable: false,
      value: Object.freeze(api)
    });
  } catch (_) {
    window.webxdc = Object.freeze(api);
  }

  try {
    Object.defineProperty(window, "__webxdcRealtimeJoined", {
      configurable: false,
      enumerable: false,
      value: realtimeJoined
    });
  } catch (_) {
    window.__webxdcRealtimeJoined = realtimeJoined;
  }

  try {
    Object.defineProperty(window, "__webxdcReceiveRealtime", {
      configurable: false,
      enumerable: false,
      value: receiveRealtime
    });
  } catch (_) {
    window.__webxdcReceiveRealtime = receiveRealtime;
  }

  try {
    Object.defineProperty(window, "__webxdcReceiveUpdate", {
      configurable: false,
      enumerable: false,
      value: receiveUpdate
    });
  } catch (_) {
    window.__webxdcReceiveUpdate = receiveUpdate;
  }
})();

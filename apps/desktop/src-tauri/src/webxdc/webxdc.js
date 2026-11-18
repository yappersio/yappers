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

  var listeners = [];
  var pending = null;
  var timer = null;
  var lastSent = 0;

  function flush() {
    timer = null;
    if (pending === null) return;
    var update = pending;
    pending = null;
    lastSent = Date.now();
    post({ type: "send-update", payload: update.payload, summary: update.summary });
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
    pending = {
      payload: JSON.parse(text),
      summary: typeof description === "string" ? description.slice(0, 1000) : ""
    };
    if (timer === null) {
      var wait = Math.max(0, 1000 - (Date.now() - lastSent));
      timer = setTimeout(flush, wait);
    }
  }

  function setUpdateListener(callback, _serialize) {
    if (typeof callback !== "function") {
      throw new TypeError("webxdc.setUpdateListener needs a function");
    }
    listeners.push(callback);
    var initialUpdates = Array.isArray(initial.updates) ? initial.updates : [];
    if (initialUpdates.length > 0) {
      setTimeout(function () {
        for (var index = 0; index < initialUpdates.length; index += 1) {
          try {
            callback(initialUpdates[index]);
          } catch (_) {}
        }
      }, 0);
    }
    return Promise.resolve();
  }

  function receiveUpdate(update) {
    for (var index = 0; index < listeners.length; index += 1) {
      try {
        listeners[index](update);
      } catch (_) {}
    }
  }

  var api = {
    selfAddr: initial.selfAddr,
    selfName: initial.selfName,
    sendUpdate: sendUpdate,
    setUpdateListener: setUpdateListener,
    sendUpdateInterval: 1000,
    sendUpdateMaxSize: 16000
  };
  api.yappers = Object.freeze({
    api: 1,
    context: initial.context,
    canWrite: Boolean(initial.canWrite)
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
    Object.defineProperty(window, "__webxdcReceiveUpdate", {
      configurable: false,
      enumerable: false,
      value: receiveUpdate
    });
  } catch (_) {
    window.__webxdcReceiveUpdate = receiveUpdate;
  }
})();

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { listen } from '@tauri-apps/api/event';
import { installTauriMock } from '../product-shell-mock.mjs';

function setup() {
  const window = new EventTarget();
  Object.assign(window, { setTimeout, clearTimeout, setInterval, clearInterval });
  globalThis.window = window;
  globalThis.document = new EventTarget();
  installTauriMock({ snapshot: { revision: 1, account: { state: 'uninitialized' },
    backend: { network: { state: 'unconfigured' } } }, activity: [], conversationPages: [], settings: {} });
  return window;
}

test('SDK unlisten releases its transformed callback across repeated route subscriptions', async () => {
  const window = setup();
  for (let subscription = 0; subscription < 100; subscription++) {
    const received = [];
    const stop = await listen('memory-proof', event => received.push(event.payload));
    const [callbackId] = Object.keys(window.__TAURI_INTERNALS__.callbacks);
    assert.equal(window.__HUB_TEST__.resources().callbacks, 1);
    window.__TAURI_INTERNALS__.callbacks[callbackId]({ id: subscription + 1,
      event: 'memory-proof', payload: subscription });
    assert.deepEqual(received, [subscription]);
    await stop();
    assert.equal(window.__HUB_TEST__.resources().callbacks, 0);
    assert.equal(window.__HUB_TEST__.resources().nativeEventListeners, 0);
    assert.equal(window.__TAURI_INTERNALS__.callbacks[callbackId], undefined);
  }
});

test('unlistening one event preserves a separate active event callback', async () => {
  const window = setup();
  const first = await listen('first', () => undefined);
  const second = await listen('second', () => undefined);
  assert.equal(window.__HUB_TEST__.resources().callbacks, 2);
  await first();
  assert.equal(window.__HUB_TEST__.resources().callbacks, 1);
  assert.equal(window.__HUB_TEST__.resources().nativeEventListeners, 1);
  await second();
  assert.equal(window.__HUB_TEST__.resources().callbacks, 0);
  assert.equal(window.__HUB_TEST__.resources().nativeEventListeners, 0);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import { compareReference, readReference } from './reference-rules.mjs';

const snapshot = { version: 1, state: 'chat', look: 'sky-light', viewport: { width: 1440, height: 900 },
  missing: [], nodes: { stage: { geometry: { x: 10, y: 20, width: 800, height: 700 },
    style: { color: 'rgb(1, 2, 3)', fontSize: '16px', fontStretch: '100%',
      textTransform: 'none', borderTopWidth: '1px' } } } };
test('identical static reference passes; one pixel geometry drift is allowed', () => {
  const actual = structuredClone(snapshot);
  actual.nodes.stage.geometry.x += 1;
  assert.deepEqual(compareReference(actual, snapshot), []);
});
for (const [field, value, rule] of [['x', 12, 'GEOMETRY'], ['color', 'red', 'STYLE'],
  ['fontSize', '17px', 'STYLE'], ['fontStretch', 'condensed', 'STYLE'],
  ['textTransform', 'uppercase', 'STYLE'], ['borderTopWidth', '2px', 'STYLE']]) {
  test(`synthetic ${field} mutation fails`, () => {
    const actual = structuredClone(snapshot);
    actual.nodes.stage[field === 'x' ? 'geometry' : 'style'][field] = value;
    assert.equal(compareReference(actual, snapshot)[0].rule, rule);
  });
}
test('missing reference fails without generating one', async () => {
  assert.equal(compareReference(snapshot, null)[0].rule, 'REFERENCE');
  await assert.rejects(readReference('nonexistent-reference-directory', 'sky-light', 'chat'));
});

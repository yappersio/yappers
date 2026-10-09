import { readFile } from 'node:fs/promises';
import path from 'node:path';

export async function readReference(directory, look, state) {
  const manifest = JSON.parse(await readFile(path.join(directory, 'manifest.json'), 'utf8'));
  const name = `${look}--${state}.json`;
  if (manifest.version !== 1 || manifest.review?.status !== 'agent-reviewed' ||
      !manifest.files?.includes(name)) throw new Error(`Unapproved or missing reference: ${name}`);
  return JSON.parse(await readFile(path.join(directory, name), 'utf8'));
}

export function compareReference(actual, expected) {
  const issues = [];
  const report = (rule, target, detail) => issues.push({ rule, target, detail });
  if (!expected || expected.version !== 1 || !expected.nodes) {
    report('REFERENCE', 'snapshot', 'Missing or unsupported reference');
    return issues;
  }
  for (const field of ['version', 'state', 'look']) {
    if (actual[field] !== expected[field]) report('IDENTITY', field, `${actual[field]} != ${expected[field]}`);
  }
  if (JSON.stringify(actual.viewport) !== JSON.stringify(expected.viewport)) {
    report('VIEWPORT', 'snapshot', 'Canonical viewport differs');
  }
  for (const key of actual.missing ?? []) report('MISSING', key, 'Required anatomy absent');
  for (const key of expected.missing ?? []) report('REFERENCE', key, 'Incomplete reference anatomy');
  for (const key of new Set([...Object.keys(expected.nodes), ...Object.keys(actual.nodes)])) {
    const first = actual.nodes[key], second = expected.nodes[key];
    if (!first || !second) { report('ANATOMY', key, 'Node added or missing'); continue; }
    for (const field of new Set([...Object.keys(first.geometry), ...Object.keys(second.geometry)])) {
      if (!Number.isFinite(first.geometry[field]) || !Number.isFinite(second.geometry[field]) ||
          Math.abs(first.geometry[field] - second.geometry[field]) > 1) {
        report('GEOMETRY', key, `${field}: ${first.geometry[field]} != ${second.geometry[field]} (1px tolerance)`);
      }
    }
    for (const field of new Set([...Object.keys(second.style), ...Object.keys(first.style)])) {
      if (first.style[field] !== second.style[field]) {
        report('STYLE', key, `${field}: ${first.style[field]} != ${second.style[field]}`);
      }
    }
  }
  return issues;
}

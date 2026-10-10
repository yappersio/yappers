import { writeFile } from 'node:fs/promises';

// A short owned-browser memory-infra trace exposes allocator names even when
// Windows native sampling lacks symbols. It never applies memory pressure.
export async function captureNativeMemoryDump(client, filename) {
  const events = [], collect = event => events.push(...event.value);
  let timer, finish, started = false;
  const complete = new Promise((resolve, reject) => {
    finish = resolve;
    timer = setTimeout(() => reject(new Error('Memory trace completion timed out')), 30000);
  });
  client.once('Tracing.tracingComplete', finish);
  complete.catch(() => undefined);
  client.on('Tracing.dataCollected', collect);
  try {
    await client.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: {
      includedCategories: ['disabled-by-default-memory-infra'], excludedCategories: ['*'],
      traceBufferSizeInKb: 8192, recordMode: 'recordUntilFull',
    } });
    started = true;
    const dump = await client.send('Tracing.requestMemoryDump', { deterministic: false, levelOfDetail: 'detailed' });
    await client.send('Tracing.end'); started = false;
    await complete;
    await writeFile(filename, JSON.stringify({ dump, events }));
    return { success: dump.success, events: events.length, dumpGuid: dump.dumpGuid };
  } finally {
    clearTimeout(timer);
    client.off('Tracing.tracingComplete', finish);
    client.off('Tracing.dataCollected', collect);
    if (started) await client.send('Tracing.end').catch(() => undefined);
  }
}

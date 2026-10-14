import { describe, expect, it } from 'vitest';

const versionModule: string = '../../../scripts/android-play-version.mjs';
const { androidVersion } = await import(/* @vite-ignore */ versionModule) as {
  androidVersion: (version: string, previousCode?: number) => { name: string; code: number };
};
describe('Play version encoding', () => {
  it('keeps the existing 0.1.0 Android versionCode', () => {
    expect(androidVersion('0.1.0')).toEqual({ name: '0.1.0', code: 1000 });
  });
  it('increases across patch, minor and major rollovers', () => {
    expect(androidVersion('0.2.0', androidVersion('0.1.999').code).code).toBe(2000);
    expect(androidVersion('1.0.0', androidVersion('0.999.999').code).code).toBe(1000000);
  });
  it.each(['0.0.0', '0.1000.0', '1.0.1000', '2101.0.0', '1.0.0-beta.1', '01.0.0', '1.0'])('rejects ambiguous or unsupported %s', version => {
    expect(() => androidVersion(version)).toThrow();
  });
  it('requires a greater code than every previously uploaded release', () => {
    expect(() => androidVersion('0.1.0', 1000)).toThrow();
    expect(() => androidVersion('0.1.0', 1001)).toThrow();
    expect(androidVersion('0.1.1', 1000).code).toBe(1001);
    expect(() => androidVersion('0.1.1', NaN)).toThrow();
  });
  it('accepts the Play upper bound and rejects the next patch', () => {
    expect(androidVersion('2100.0.0').code).toBe(2100000000);
    expect(() => androidVersion('2100.0.1')).toThrow();
  });
});

// A bounded least-recently-used cache with both an entry count and an approximate byte budget.
// Map iteration order is recency order: the first entry is the least recently used. Values too
// large for the whole byte budget are not cached. Eviction calls `onEvict` so owned object URLs
// are revoked exactly once.

export interface BoundedLruOptions<V> {
  maxEntries: number;
  maxBytes: number;
  /** Approximate retained bytes of one value. */
  sizeOf(value: V): number;
  onEvict?(value: V, key: string): void;
}

export class BoundedLruCache<V> {
  private readonly entries = new Map<string, { value: V; bytes: number }>();
  private totalBytes = 0;

  constructor(private readonly options: BoundedLruOptions<V>) {}

  get size(): number {
    return this.entries.size;
  }

  get bytes(): number {
    return this.totalBytes;
  }

  /** The keys held, in recency order. */
  keys(): string[] {
    return [...this.entries.keys()];
  }

  get(key: string): V | undefined {
    const entry = this.entries.get(key);
    if (entry === undefined) return undefined;
    this.entries.delete(key);
    this.entries.set(key, entry);
    return entry.value;
  }

  peek(key: string): V | undefined {
    return this.entries.get(key)?.value;
  }

  set(key: string, value: V): void {
    const previous = this.entries.get(key);
    if (previous !== undefined) {
      this.entries.delete(key);
      this.totalBytes -= previous.bytes;
      this.options.onEvict?.(previous.value, key);
    }
    const bytes = Math.max(0, Math.floor(this.options.sizeOf(value)));
    if (this.options.maxEntries <= 0 || bytes > this.options.maxBytes) {
      this.trim();
      return;
    }
    this.entries.set(key, { value, bytes });
    this.totalBytes += bytes;
    this.trim();
  }

  delete(key: string): boolean {
    const entry = this.entries.get(key);
    if (entry === undefined) return false;
    this.entries.delete(key);
    this.totalBytes -= entry.bytes;
    this.options.onEvict?.(entry.value, key);
    return true;
  }

  clear(): void {
    for (const [key, entry] of this.entries) this.options.onEvict?.(entry.value, key);
    this.entries.clear();
    this.totalBytes = 0;
  }

  private trim(): void {
    while (this.entries.size > this.options.maxEntries || this.totalBytes > this.options.maxBytes) {
      const first = this.entries.entries().next().value as [string, { value: V; bytes: number }] | undefined;
      if (first === undefined) return;
      const [key, entry] = first;
      this.entries.delete(key);
      this.totalBytes -= entry.bytes;
      this.options.onEvict?.(entry.value, key);
    }
  }
}

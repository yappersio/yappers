/** Private view-adoption ownership; never part of the Dock document or an IPC payload. */
export interface HomeReorderLease { readonly accountId: string; readonly epoch: number; }
export function createHomeReorderScope() {
  let epoch = 0;
  let current: HomeReorderLease | null = null;
  return {
    activate(accountId: string): HomeReorderLease {
      current = { accountId, epoch: ++epoch };
      return current;
    },
    capture(accountId: string): HomeReorderLease | null {
      return current?.accountId === accountId ? current : null;
    },
    isCurrent(lease: HomeReorderLease, accountId: string): boolean {
      return current === lease && lease.accountId === accountId;
    },
    retire(lease: HomeReorderLease): void {
      if (current === lease) current = null;
    },
  };
}

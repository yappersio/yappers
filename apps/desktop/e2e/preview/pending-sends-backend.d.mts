export interface PreviewPendingSend {
  requestId: string;
  intent: string;
  state: 'queued' | 'failed';
  errorCode: string | null;
  createdAtMs: number;
}
export function createPendingSendsBackend(): {
  handles(command: string): boolean;
  invoke(command: string, args?: {requestId?: string; intent?: string; failed?: boolean; errorCode?: string | null}): PreviewPendingSend[] | boolean | null;
  committed(requestId: string): boolean;
};

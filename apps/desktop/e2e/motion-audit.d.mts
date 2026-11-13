export interface MotionAllowlistEntry {
  key: string;
  reason: string;
}

export interface MotionAuditResult {
  files: number;
  occurrences: Array<{
    file: string;
    kind: string;
    property: string;
    context: string;
    line: number;
    count: number;
    key: string;
    allowed: string | null;
    reason: string | null;
  }>;
  newKeys: string[];
  unusedKeys: string[];
}

export function scanMotion(
  root: string,
  allowlist?: { entries: MotionAllowlistEntry[] },
): MotionAuditResult;

export function renderReport(result: MotionAuditResult): string;

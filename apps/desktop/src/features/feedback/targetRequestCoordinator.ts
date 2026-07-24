export interface RequestTarget {
  targetId: string;
  generation: number;
}

function targetKey(target: RequestTarget): string {
  return `${target.targetId}:${target.generation}`;
}

export function createTargetRequestCoordinator() {
  let activeTarget: RequestTarget | null = null;
  const inFlight = new Set<string>();

  return {
    activate(target: RequestTarget | null) {
      activeTarget = target;
    },
    isInFlight(target: RequestTarget): boolean {
      return inFlight.has(targetKey(target));
    },
    async run<Result>(
      target: RequestTarget,
      request: () => Promise<Result>,
      accept: (result: Result) => void,
    ): Promise<boolean> {
      const key = targetKey(target);
      if (
        activeTarget === null ||
        targetKey(activeTarget) !== key ||
        inFlight.has(key)
      ) {
        return false;
      }
      inFlight.add(key);
      try {
        const result = await request();
        if (activeTarget !== null && targetKey(activeTarget) === key) {
          accept(result);
        }
      } finally {
        inFlight.delete(key);
      }
      return true;
    },
  };
}

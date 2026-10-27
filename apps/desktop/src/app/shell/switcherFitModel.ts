export type SwitcherDensity = "names" | "short" | "icons";
const STAGES: SwitcherDensity[] = ["names", "short", "icons"];
/** A richer mode must clear its remembered budget before returning. */
export class SwitcherFitMemory {
  density: SwitcherDensity = "names";
  private required = [0, 0];
  reset() {
    this.density = "names";
    this.required = [0, 0];
  }
  measure(budget: number, overflow: number, clipped: boolean, gap: number): SwitcherDensity {
    const stage = STAGES.indexOf(this.density);
    if (stage > 0 && budget >= this.required[stage - 1] + gap) this.density = STAGES[stage - 1];
    else if (stage < 2 && (overflow > 1 || (this.density === "names" && clipped))) {
      this.required[stage] = clipped && overflow <= 1 ? Infinity : budget + overflow;
      this.density = STAGES[stage + 1];
    }
    return this.density;
  }
}

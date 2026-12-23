// Spul's own speed budgets and the numbers measured against them, mirroring
// spec/performance.schema.json. See spec/performance.md.
import type { Platform } from "./protocol.ts";

/** What a number counts. */
export const BUDGET_UNITS = ["ms", "bytes", "count"] as const;
export type BudgetUnit = (typeof BUDGET_UNITS)[number];

/** How a budget is judged: over its limit, above the pull request's base, or
 * by the nightly run alone. */
export const BUDGET_GATES = ["exact", "compared", "nightly"] as const;
export type BudgetGate = (typeof BUDGET_GATES)[number];

/** One number Spul keeps to. */
export interface Budget {
  /** What the number is, for a person. */
  measures: string;
  /** The sample project it is measured on. */
  sample?: string;
  /** The places it is measured: a browser, or a platform other than the web.
   * Absent when no app runs. */
  on?: string[];
  unit: BudgetUnit;
  gate: BudgetGate;
  /** The most it may be, everywhere or for each place in on. Absent until a
   * first measurement sets it. */
  limit?: number | Record<string, number>;
  /** How far above its base a compared number may be, as a share of it.
   * One that blocks has it. */
  margin?: number;
  /** Whether a miss fails CI; true when absent. */
  blocks?: boolean;
}

/** The whole of budgets.toml: each budget by id. */
export interface BudgetsConfig {
  budgets: Record<string, Budget>;
}

/** The machine that measured. */
export interface Machine {
  /** Whose it is, such as github-hosted. Never a person's or a host's name,
   * because results are published. */
  runner: string;
  /** The processor's model, as the system names it. */
  processor: string;
  /** The logical processors Spul can use. */
  cores: number;
  memory_bytes: number;
  /** The operating system, with its version. */
  os: string;
  arch: "x86_64" | "aarch64";
}

/** One number, measured: Result in the schema. */
export interface BudgetResult {
  /** The budget's id. */
  budget: string;
  /** The median of the samples. */
  value: number;
  unit: BudgetUnit;
  /** How many samples were taken. */
  samples: number;
  /** The middle half of the samples. */
  spread: { p25: number; p75: number };
  /** The full name of the commit that was measured. */
  commit: string;
  /** When the run that measured it started, in RFC 3339. */
  measured_at: string;
  machine: Machine;
  /** Where the app under test ran; absent when none did. */
  platform?: Platform;
}

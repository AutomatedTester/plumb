// The agents a live run tries the skills with, each as its own command line
// tool: what people run, which finds the skills by itself. This says how to
// start each one with nobody there to answer it, and how to read what it
// says of its run.

/** What an agent's own output says of its run. */
export interface Usage {
  /** In US dollars: the agent's own figure, or worked out from its tokens. */
  cost?: number;
  turns?: number;
  /** Why the run ended early, when that was not the agent's choice. */
  error?: string;
}

export interface Host {
  /** The command, on PATH. */
  command: string;
  /** The variable the key comes in, named as its GitHub secret is. */
  key: string;
  /** The variable the agent reads it from. */
  reads: string;
  model: string;
  args: (prompt: string, model: string) => string[];
  usage: (lines: Line[], model: string) => Usage;
}

/** One line of an agent's output, which is JSON. */
export type Line = Record<string, unknown>;

/** The most one task may cost, in US dollars, where the agent can hold to it. */
const BUDGET = 5;

/** US dollars for a million tokens, from
 * https://developers.openai.com/api/docs/pricing (2026-12-23). */
const PRICES: Record<string, { input: number; cached: number; output: number }> = {
  "gpt-6.3-astra": { input: 8, cached: 0.4, output: 40 },
  "gpt-6.2-sol": { input: 2, cached: 0.1, output: 10 },
  "gpt-6.1-terra": { input: 1, cached: 0.05, output: 5 },
};

const number = (value: unknown) => (typeof value === "number" ? value : 0);
const text = (value: unknown) => (typeof value === "string" ? value : JSON.stringify(value));

export const HOSTS: Record<string, Host> = {
  claude: {
    command: "claude",
    key: "ANTHROPIC_API_KEY",
    reads: "ANTHROPIC_API_KEY",
    model: "claude-opus-5-6",
    args: (prompt, model) => [
      "--print",
      prompt,
      ...["--model", model],
      ...["--max-budget-usd", String(BUDGET)],
      ...["--output-format", "stream-json", "--verbose"],
      ...["--setting-sources", "project"],
      "--no-session-persistence",
      "--dangerously-skip-permissions",
    ],
    usage: (lines) => {
      const last = lines.findLast((l) => l["type"] === "result");
      if (!last) return { error: "it ended without a result" };
      const failed = last["is_error"] === true || last["subtype"] !== "success";
      return {
        cost: number(last["total_cost_usd"]),
        turns: number(last["num_turns"]),
        ...(failed ? { error: `${text(last["subtype"])}: ${text(last["result"] ?? last["errors"] ?? "")}` } : {}),
      };
    },
  },
  codex: {
    command: "codex",
    key: "OPENAI_API_KEY",
    reads: "CODEX_API_KEY",
    model: "gpt-6.2-sol",
    args: (prompt, model) => ["exec", "--json", "--ephemeral", "--trust", "--model", model, "--sandbox", "danger-full-access", prompt],
    usage: (lines, model) => {
      const done = lines.filter((l) => l["type"] === "turn.completed").map((l) => l["usage"] as Line | undefined);
      const sum = (field: string) => done.reduce((all, usage) => all + number(usage?.[field]), 0);
      const failed = lines.findLast((l) => l["type"] === "turn.failed" || l["type"] === "error");
      const price = PRICES[model];
      const cached = sum("cached_input_tokens");
      const cost = price && ((sum("input_tokens") - cached) * price.input + cached * price.cached + sum("output_tokens") * price.output) / 1e6;
      return {
        turns: lines.filter((l) => l["type"] === "item.completed").length,
        // It gives its tokens at the end of a turn, so one cut short cost
        // something, but not how much.
        ...(cost === undefined || done.length === 0 ? {} : { cost }),
        ...(done.length === 0 ? { error: failed ? text(failed["message"] ?? failed["error"]) : "it ended without finishing a turn" } : {}),
      };
    },
  },
};

/** The lines of an agent's output that are JSON objects. */
export function linesOf(output: string): Line[] {
  return output.split("\n").flatMap((line) => {
    try {
      const value: unknown = JSON.parse(line);
      return value !== null && typeof value === "object" && !Array.isArray(value) ? [value as Line] : [];
    } catch {
      return [];
    }
  });
}

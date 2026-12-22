// A scripted agent that follows one of the skills Plumb ships for agents
// (spec/skills.md), with a script in place of a model. It works through the
// skill's steps in order and plays the script's move for each. A move may
// call only the methods its step names, and use only what an earlier move
// kept, so a skill that leaves out a call or a step leaves the agent stuck,
// as it would leave a model guessing.
//
// The steps are the numbered items under the skill's "## Steps" heading,
// each starting with a bold title. The agent reads the source, with its
// references still in it, so a scenario needs no rendered skill.
import type { Caller, Method, Methods } from "../../../client/ts/src/index.ts";

/** One step of a skill, and what it tells an agent to use. */
export interface Step {
  title: string;
  /** The methods its references name. */
  methods: ReadonlySet<Method>;
  /** The commands that are no method, as the skill writes them. */
  commands: readonly string[];
}

/** The skill did not tell the agent enough to go on. */
export class Stuck extends Error {
  constructor(message: string) {
    super(message);
    this.name = "Stuck";
  }
}

/** The lines of each step, by title, and where the steps are in `lines`. */
interface Item {
  title: string;
  from: number;
  to: number;
}

const HEADING = "## Steps";

function items(lines: string[]): Item[] {
  const start = lines.indexOf(HEADING);
  if (start === -1) throw new Error(`the skill has no "${HEADING}" heading`);
  const found: Item[] = [];
  let fenced = false;
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i++) {
    const line = lines[i]!;
    if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
    if (fenced) continue;
    if (/^##? /.test(line)) {
      end = i;
      break;
    }
    if (!/^\d+\. /.test(line)) continue;
    const title = /^\d+\. \*\*(.+?)\.?\*\*/.exec(line)?.[1];
    if (title === undefined) throw new Error(`a step starts with a bold title on its first line: ${line}`);
    if (found.some((s) => s.title === title)) throw new Error(`the skill has two steps called "${title}"`);
    found.push({ title, from: i, to: end });
  }
  if (found.length === 0) throw new Error(`the skill has no numbered steps under "${HEADING}"`);
  return found.map((item, i) => ({ ...item, to: found[i + 1]?.from ?? end }));
}

/** The skill's steps, as an agent with a shell reads them. */
export function parseSkill(source: string): Step[] {
  const lines = source.split(/\r?\n/);
  return items(lines).map(({ title, from, to }) => {
    const text = lines.slice(from, to).join("\n").replace(/^\{\{only mcp\}\}$[^]*?^\{\{end\}\}$/gm, "");
    // `{{value` and `{{field` may name a definition instead, which has no dot.
    const methods = [...text.matchAll(/\{\{(?:tool|param|call|field|value)\s+([a-z]+\.[a-z]+)/g)].map((m) => m[1] as Method);
    const commands = [...text.matchAll(/\{\{command\s+([^}]+?)\s*\}\}/g)].map((m) => m[1]!.replace(/\s+/g, " "));
    return { title, methods: new Set(methods), commands };
  });
}

/** The skill without one of its steps. */
export function withoutStep(source: string, title: string): string {
  const lines = source.split(/\r?\n/);
  const item = items(lines).find((s) => s.title === title);
  if (item === undefined) throw new Error(`the skill has no step "${title}"`);
  lines.splice(item.from, item.to - item.from);
  return lines.join("\n");
}

export interface Ran {
  code: number;
  stdout: string;
  stderr: string;
}

/** The agent. It is a Caller, so a move can give it to Session.start or
 * Session.fork and drive the app as a test does. */
export class Agent implements Caller {
  readonly #caller: Caller;
  readonly #run: ((args: string[]) => Promise<Ran>) | undefined;
  readonly #kept = new Map<string, unknown>();
  #step: Step | undefined;

  /** `run` runs the plumb binary with some arguments. */
  constructor(caller: Caller, run?: (args: string[]) => Promise<Ran>) {
    this.#caller = caller;
    this.#run = run;
  }

  /** Turns to a step of the skill. */
  at(step: Step): void {
    this.#step = step;
  }

  async call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    if (!this.#step?.methods.has(method)) throw new Stuck(`the step "${this.#step?.title}" does not name ${method}`);
    return this.#caller.call(method, params);
  }

  /** Runs `plumb <args>`, for a command that is no method. */
  async command(...args: string[]): Promise<Ran> {
    if (!this.#step?.commands.some((c) => begins(args, c))) throw new Stuck(`the step "${this.#step?.title}" does not name plumb ${args.join(" ")}`);
    if (this.#run === undefined) throw new Error("this agent has no plumb to run");
    return this.#run(args);
  }

  /** Remembers what a later step needs, or what the scenario checks. */
  keep(name: string, value: unknown): void {
    this.#kept.set(name, value);
  }

  /** What an earlier step gave. */
  kept<T>(name: string): T {
    if (!this.#kept.has(name)) throw new Stuck(`no step so far gave the agent the ${name}`);
    return this.#kept.get(name) as T;
  }
}

/** Whether `args` start with a command's words, a `<word>` being any one. */
function begins(args: string[], command: string): boolean {
  return command.split(" ").every((word, i) => args[i] !== undefined && (/^<.+>$/.test(word) || args[i] === word));
}

/** What the script does at each step, by the step's title; for a step that
 * does not come up in this scenario, why not. */
export type Moves = Record<string, ((agent: Agent) => Promise<void>) | string>;

/** Follows the skill to its end. */
export async function play(source: string, moves: Moves, agent: Agent): Promise<void> {
  const steps = parseSkill(source);
  const titles = new Set(steps.map((s) => s.title));
  for (const title of titles) if (!(title in moves)) throw new Error(`the scenario has no move for the step "${title}"`);
  for (const title of Object.keys(moves)) if (!titles.has(title)) throw new Error(`the skill has no step "${title}"`);
  for (const step of steps) {
    const move = moves[step.title]!;
    if (typeof move === "string") continue;
    agent.at(step);
    await move(agent);
  }
}

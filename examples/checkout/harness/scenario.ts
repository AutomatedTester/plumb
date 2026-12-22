// A scenario for one of the skills Plumb ships for agents: a scripted agent
// (skill.ts) follows the skill in a project with a seeded bug, gap or
// missing tape (project.ts), and must reach the end state. It also plays the
// skill with one step cut out, for each step the scenario says is needed,
// and then must not: a step that nothing depends on is not worth an agent's
// time, and one that is must be known to be there.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { after } from "node:test";
import { PlumbError, PlumbFailure, Session, type ErrorKind } from "../../../client/ts/src/index.ts";
import { toolErrorOf } from "../../../e2e/src/outcome.ts";
import { tapelessTest } from "./harness.ts";
import { Project, type ProjectOptions } from "./project.ts";
import { Agent, play, Stuck, withoutStep, type Moves } from "./skill.ts";

/** Where Plumb's skills are. */
const SKILLS = resolve(import.meta.dirname, "../../../skills");

export interface Scenario {
  /** The directory the skill's is in, when it is not one of Plumb's. */
  skills?: string;
  /** What the project holds. */
  project?: ProjectOptions;
  /** Options of `plumb up` for the agent's daemon. */
  daemon?: string[];
  /** Brings the project to where the agent finds it. Done once: each play
   * gets a copy. */
  seed: (project: Project) => Promise<void>;
  /** What the agent does at each step. */
  moves: (project: Project) => Moves;
  /** Checks the end state: what the agent kept, and the project. */
  reached: (agent: Agent, project: Project) => Promise<void>;
  /** Steps the end state cannot be reached without. Each costs a play. */
  needed: [string, ...string[]];
}

/** Registers the tests of a scenario for `skills/<skill>/SKILL.md`. */
export function scenario(skill: string, what: string, script: Scenario): void {
  let seeded: Promise<Project> | undefined;
  const projects: Project[] = [];
  const seed = async (): Promise<Project> => {
    const project = Project.make(script.project);
    projects.push(project);
    // Without a browser every test run in the project is a tool error, which
    // the scenario would read as the skill's failure. Said here, it is one.
    await (await Session.start(await project.client())).end();
    await project.stop();
    await script.seed(project);
    await project.stop();
    return project;
  };
  after(async () => {
    await Promise.all(projects.map((project) => project.remove()));
  });

  const follow = async (source: string, cut?: string): Promise<void> => {
    const project = (await (seeded ??= seed())).copy();
    projects.push(project);
    const agent = new Agent(await project.client(...(script.daemon ?? [])), (args, env) => project.plumb(args, env));
    const moves = script.moves(project);
    if (cut !== undefined) delete moves[cut];
    try {
      await play(source, moves, agent);
      await script.reached(agent, project);
    } catch (error) {
      throw ledTo(error);
    } finally {
      await project.stop();
    }
  };
  const source = () => readFileSync(resolve(script.skills ?? SKILLS, skill, "SKILL.md"), "utf8");

  tapelessTest(`skill ${skill}: ${what}`, () => follow(source()));
  // Which steps matter does not depend on the browser, so one is enough.
  for (const step of process.env["PLUMB_BROWSER"] === "firefox" ? [] : script.needed) {
    tapelessTest(`skill ${skill}: ${what}, not without "${step}"`, async () => {
      const failed = await follow(withoutStep(source(), step), step).then(() => undefined, (error: unknown) => error);
      fellShort(step, failed);
    });
  }
}

/** What a play's `error` says of the skill. To the suite's harness a tool
 * error is neither a pass nor a fail; here the skill led the agent to it. */
export function ledTo(error: unknown): unknown {
  const detail = toolErrorOf(error);
  return detail === undefined ? error : new Error(`the skill led the agent to a tool error: ${detail}`, { cause: error });
}

/** The errors that say what was asked for is not there or cannot be used. */
const NOT_THERE: ReadonlySet<ErrorKind> = new Set(["not_found", "ambiguous", "not_actionable"]);

/** Checks that a play without `step` ended in `failed` for want of it.
 * Anything but the agent stuck or short of the end state is a mistake in the
 * script, or Plumb's own trouble, and is thrown as it is. */
export function fellShort(step: string, failed: unknown): void {
  assert.ok(failed !== undefined, `the agent got there without the step "${step}"`);
  const short = failed instanceof Stuck || failed instanceof assert.AssertionError || failed instanceof PlumbFailure;
  if (!short && !(failed instanceof PlumbError && NOT_THERE.has(failed.kind))) throw failed;
}

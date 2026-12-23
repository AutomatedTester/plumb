// Signs Claude Code in as the GitHub Actions job it runs in, with no stored
// key (https://platform.claude.com/docs/en/manage-claude/wif-providers/github-actions).
//
// GitHub gives the job a token that says which workflow it is. Claude Code
// trades that for one of Anthropic's, by a rule in the Claude Console. The
// trade works once for each token and lasts ten minutes at most, which is less
// than a task, so the file Claude Code reads always has a new one.
import { mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const AUDIENCE = "https://api.anthropic.com";
const FILE = "ANTHROPIC_IDENTITY_TOKEN_FILE";
const NEEDED = ["ANTHROPIC_FEDERATION_RULE_ID", "ANTHROPIC_ORGANIZATION_ID"];
const OPTIONAL = ["ANTHROPIC_SERVICE_ACCOUNT_ID", "ANTHROPIC_WORKSPACE_ID"];
const GITHUB = ["ACTIONS_ID_TOKEN_REQUEST_URL", "ACTIONS_ID_TOKEN_REQUEST_TOKEN"];

/** What no agent is given unless it signs in with it. The job's own variables,
 * the last two, stay readable to a program that looks for them, so an agent
 * that must not sign in as the job runs in one without id-token: write. */
export const SIGN_IN = [...NEEDED, ...OPTIONAL, FILE, "ANTHROPIC_IDENTITY_TOKEN", "ANTHROPIC_AUTH_TOKEN", ...GITHUB];

export interface Identity {
  /** The variables Claude Code signs in with. */
  variables: Record<string, string>;
  /** Puts a new token there now, as one works once. */
  renew: () => Promise<void>;
  stop: () => void;
}

/** Keeps a new token in a file until it is stopped, or gives nothing when the
 * environment names no rule. */
export async function identity(env: NodeJS.ProcessEnv, every = 60_000): Promise<Identity | undefined> {
  // A variable that is not set on GitHub comes as an empty one.
  if (NEEDED.some((name) => !env[name])) return undefined;
  const [url, token] = GITHUB.map((name) => env[name]);
  if (!url || !token) throw new Error(`${GITHUB[0]} is not set: the job needs the permission id-token: write`);

  const dir = mkdtempSync(join(tmpdir(), "identity-"));
  const file = join(dir, "token");
  const renew = async () => {
    const asked = new URL(url);
    asked.searchParams.set("audience", AUDIENCE);
    const answer = await fetch(asked, { headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(30_000) });
    if (!answer.ok) throw new Error(`GitHub gave no identity token: ${answer.status}`);
    const { value } = (await answer.json()) as { value: string };
    // Renamed into place, so that nobody reads half of one.
    writeFileSync(`${file}.new`, value, { mode: 0o600 });
    renameSync(`${file}.new`, file);
  };
  try {
    await renew();
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    throw e;
  }
  let stopped = false;
  let timer: NodeJS.Timeout;
  const later = () => {
    timer = setTimeout(async () => {
      try {
        await renew();
      } catch (e) {
        // The token there was stays, and the next may do better.
        if (!stopped) console.error(String(e));
      }
      if (!stopped) later();
    }, every).unref();
  };
  later();
  const given = [...NEEDED, ...OPTIONAL].filter((name) => env[name]).map((name) => [name, env[name]!]);
  return {
    variables: { ...Object.fromEntries(given), [FILE]: file },
    renew,
    stop: () => {
      stopped = true;
      clearTimeout(timer);
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

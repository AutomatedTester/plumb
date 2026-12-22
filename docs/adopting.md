# Adopting Plumb

An app adopts Plumb one rung at a time, and each rung pays off without the
next.

| Rung | What you add | What the app must provide | What you gain |
| --- | --- | --- | --- |
| 1: Record | Your WebDriver BiDi suite, pointed at Plumb's endpoint | Nothing | A timeline of every run, and the live view |
| 2: Probe | Plumb's probe in the page | Nothing, unless it has background work of its own to declare | Tests that know when the app is settled, with no waits or retries |
| 3: Network | Tapes, recorded once and then replayed | A back end that tapes can stand in for | Runs that do not need live services |
| 4: Clock and data | A virtual clock, and a saved starting state for each test | Time read through the platform's own calls | Runs that repeat exactly, and the first divergence when one fails |
| 5: Impact graph | Your build, read by Plumb | A build that can say what depends on what, and [service addresses read from the environment](#service-addresses-come-from-the-environment) | Only the tests a change reaches, and what the change leaves untested |

## Service addresses come from the environment

**A rule of rung 5:** the app and its tests read the address of each service
they use (a database, an API, a queue) from an environment variable. None is
written in the code.

This is the rung where Plumb runs code it has broken on purpose.
`plumb gaps --unverified` breaks each function you changed, in a copy of the
repository, and runs your tests to see whether one notices. What it broke may
be the check that stops a test from deleting something. The files it works on
are a copy, but the services are the ones your tests always use.

An address that comes from a variable can be changed for one command:

```sh
DATABASE_URL=postgres://localhost/scratch plumb gaps --unverified
```

One that is written in the code cannot, and the broken code reaches the live
service.

### Changing code that does not

Before:

```js
const db = connect("postgres://db.internal/shop");
```

After:

```js
const url = process.env.DATABASE_URL;
if (!url) throw new Error("set DATABASE_URL");
const db = connect(url);
```

In Python, `os.environ["DATABASE_URL"]` does the same, and fails when it is
not set.

Do not fall back to the live address when the variable is missing: a
misspelt name would then reach it without a word. To keep a default for
everyday work, put it in a `.env` file.

### Which value the tests get

- **A variable on the command** reaches the builds and the tests, so it also
  changes an address that a build writes into a web page.
- **A `.env` file** is copied with the repository, even if git ignores it.
  Node's `--env-file` and `process.loadEnvFile`, and Python's `python-dotenv`,
  keep a variable that is already set, so the one on the command wins. If your
  loader is told to override, the file wins.
- **With `--daemon`**, the tests get the environment that daemon was started
  with, and a variable on `plumb gaps` changes nothing. Set it where the
  daemon starts, or leave `--daemon` out:

  ```sh
  DATABASE_URL=postgres://localhost/scratch plumb up
  plumb gaps --unverified --daemon ws://127.0.0.1:7777
  ```

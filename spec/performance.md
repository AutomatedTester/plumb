# Performance

Spul keeps its own speed to a budget: a number in a file, which a pull
request may not break. These budgets are about Spul, not about the apps it
tests. The shapes are in
[`performance.schema.json`](performance.schema.json).

## The budget file

`budgets.toml`, at the root of this repository, names every budget:

```toml
[budgets.tap-round-trips]
measures = "Browser round trips for one tap on a small page"
sample = "small-page"
on = ["chrome", "firefox"]
unit = "count"
gate = "exact"
limit = { chrome = 9, firefox = 12 }
```

| Key | Meaning |
| --- | --- |
| `measures` | What the number is, for a person. |
| `sample` | The sample project it is measured on, by the benchmark runner's name for it. Absent when the number is about no project. |
| `on` | The places it is measured, each with a result of its own: a browser's name on the web, and the platform's name elsewhere ([platforms.md](platforms.md)). Absent when no app runs. |
| `unit` | `ms`, `bytes` or `count`. |
| `gate` | How it is judged (below). |
| `limit` | The most it may be, itself included: one number, or one for each place in `on`. |
| `margin` | For `compared`: how far above its base it may be, as a share of the base. `0.1` is 10%. |
| `blocks` | Whether a miss fails CI, as it does when this is absent. With `false` a miss is only reported. |

A budget with no `limit`, or none for a place, has not been measured there
yet. Its number is recorded and judged against no limit; a `compared` one is
still judged against its base. A `compared` budget that blocks needs a
`margin`. One that only reports may go without until its noise is known, and
then its report gives the difference and no verdict. A key of `limit` that is
not in `on` is an error in the file, which the schema cannot express:
`BudgetsConfig::problems` in `crates/spul-protocol` finds it, and whatever
reads the file refuses it.

An id keeps its meaning, because the results of earlier commits carry it. A
budget that comes to measure something else gets a new id, and so does the
same measurement on another kind of device: an emulator and a phone never
share one.

## Judging

| `gate` | On a pull request | Each night, on `trunk` |
| --- | --- | --- |
| `exact` | Over its limit, it fails. | Over its limit, it fails. |
| `compared` | Above its base by more than `margin`, it fails. | Over its limit, it fails. |
| `nightly` | It is not judged. | Over its limit, it fails. |

- **Exact numbers** are the same on every run, so a time cannot be one. A
  pull request that needs more raises the limit, where a reviewer sees it.
  One that needs less passes, and the report asks for the limit to come
  down, so that the gain is kept. Samples that differ from each other are an
  error of the measurement, not a result.
- **Compared numbers** depend on the machine, so a pull request's is never
  compared with one from another machine. The pull request, merged into its
  base branch, and that branch as it is without it are built and measured in
  turn on the same one, so that nothing but the pull request differs.
  A number the base does not have, such as a new budget's, is reported and
  not compared. The nightly run catches a drift of many small rises that
  each passed. Its machine varies too, so a limit on a time has to leave
  room for the slowest it may get.
- **Unclear is its own answer.** When the samples are too noisy to say which
  side of the margin or the limit a number is on, the answer is `unclear`.
  It is never a pass or a fail: the report says so, and CI goes on.
- **A number that could not be measured** leaves no result. The report names
  it as a tool error, and CI fails if its budget blocks, because a gate that
  measured nothing has let the change through unseen.

The benchmark runner alone judges, by these rules and the pull request's own
`budgets.toml`. CI runs it and takes its answer, so nothing else needs to
know how it weighs the samples.

## Results

Each run that measures writes one `Result` for each number and place:

```json
{
  "budget": "tap-to-settled",
  "value": 83.6,
  "unit": "ms",
  "samples": 30,
  "spread": { "p25": 81.9, "p75": 87.2 },
  "commit": "42688b57a16006583cdf8cd335da9cbba720ef63",
  "measured_at": "2026-12-24T03:12:45Z",
  "machine": {
    "runner": "github-hosted",
    "processor": "AMD EPYC 7763 64-Core Processor",
    "cores": 4,
    "memory_bytes": 16772579328,
    "os": "Ubuntu 24.04.3 LTS",
    "arch": "x86_64"
  },
  "platform": { "name": "web", "browser": "chrome", "version": "159.0.7900.12" }
}
```

`value` is the median of the samples, and `spread` their middle half: a
quantile `p` of `n` sorted samples is at rank `(n - 1) * p` counted from 0,
interpolated linearly between the two samples around it. `measured_at` is
when the run started, so all of a run's results share it. `machine` is where
Spul ran and `platform` where the app did, which for a phone or an emulator
are not the same thing. For the slowest CI job, `commit` is the one CI ran
on and `machine` the one that ran the job. The Rust and TypeScript types are named `BudgetResult`,
because both languages have a `Result` or use the word widely.

The nightly run appends its results to `results.jsonl`, one to a line and
oldest first, on the branch `performance-results`, which nothing else writes
to. Anything that quotes a number of Spul's reads it from there. A number
measured anywhere else, such as on a developer's laptop, stays out of it.

## Changing it

The budget file's shape and the result record change in a contract pull
request, with the schema, the Rust types in `crates/spul-protocol` and the
TypeScript types in `client/ts`. A new budget, or a new limit, is a change to
`budgets.toml` alone.

---
name: plumb-sample
description: Finds what a change broke. A sample for the tests of the scenario harness.
---

# Find what a change broke

## Steps

1. **Run the tests.** Call
   {{call test.run {"selection": "affected", "filter": "npm:@plumb/checkout"}}}.
2. **Read what failed.** Each of the {{field test.run items}} has an outcome.

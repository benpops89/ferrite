# Routing recovery and benchmark — Design

Date: 2026-11-23
Status: implemented — see `2026-11-23-routing-recovery-results.md`
Supersedes: the open "ML v2" direction. The model stays as it is (opt-in,
unembedded); this work is about the router.

## Intent & Why

The product decision is now explicit: **ferrite's router is the thing that must
get better.** The recovered density prior is not the lever, and more training
data is not the next step.

A census of the current router on 100 real boards from `sinter/boards`:

| Outcome | Boards |
| --- | ---: |
| Fully routed | 69 |
| Partially routed (32 nets total) | 12 |
| Exceeded 90 s | 6 |
| Structurally unroutable (8 no outline, 2 parse, 2 too large, 1 too small) | 13 |

Runtime on the routable set: median 3.7 s, p90 38 s, max 80 s. Output is
deterministic (byte-identical across repeated runs).

Reading the router against those failures found five defects, none of which is a
data or model problem:

1. **Every pad blocks every copper layer.** `route()` paints each pad into
   `blocked` for layers `0..4` regardless of `Pad.layers`. An SMD pad on `F.Cu`
   therefore also closes `B.Cu`, `In1.Cu`, and `In2.Cu`. This throws away
   routing capacity underneath and around every footprint and inflates A* search
   space. It is the cheapest, highest-expected-payoff fix.
2. **Pad rectangles ignore footprint rotation.** Pad *positions* are rotated by
   the footprint transform, but pad *sizes* are painted axis-aligned. Rotated
   footprints are blocked with the wrong rectangle (over- or under-blocked).
3. **There is no rip-up or retry.** The module claims "negotiated rip-up", but
   `route()` is one greedy pass: nets are ordered by pad count only, and the
   first blocked branch aborts that net permanently. `MAX_ITERS = 15` is declared
   and never used. On an ordering-sensitive board the order decides the result.
4. **Plane-net names are incomplete.** `is_plane_net` matches exact `GND`,
   `GNDA`, `AGND` and prefixes `3V3`, `5V`, `VCC`. Common names such as `+5V`,
   `+3V3`, `GNDIO`, `DGND` are missed, so those nets are routed as signals
   instead of being fanned out to a plane on four-layer boards.
5. **Failure telemetry cannot explain itself.** `closest_reach` is a straight
   line probe from start to goal; the reported bottleneck is the first
   obstruction on that line, not evidence of the actual cause. The 32 lost nets
   cannot currently be classified as escape vs corridor vs search exhaustion.

Two facts shape the scope. First, sparse boards are not the observed failure
class: the 10-net and 5-net A/B designs route 10/10 and 5/5 in ~0.1 s. The
failures we can reproduce are on denser, larger boards; the suite must still
include sparse boards so that fixing dense boards does not regress them. Second,
the router is deterministic, so a benchmark can compare wirelength exactly and
runtime with a tolerance.

## Goals

- Commit a reproducible routing benchmark: a board manifest, a runner, and a
  baseline result file, so every router change is judged on routed outcomes
  rather than anecdotes.
- Make failure telemetry good enough to classify each lost net by mechanism.
- Fix layer-aware pad blocking and rotated pad rectangles.
- Fix plane-net classification.
- Add a bounded rip-up/retry pass so a single early failure is not permanent.
- Preserve determinism and DRC cleanliness.
- Keep the quick suite under 90 s and the full suite under 12 minutes on the
  development machine.

## Non-Goals

- No ML model training, no learned net-ordering or rip-up policy, no placer
  changes, no new board sourcing. Telemetry is designed so that a future policy
  can consume it, but that is a separate project.
- No push-and-shove, walkaround, or segment-level rip-up rewrite.
- No grid-pitch change and no new fanout/escape geometry beyond what the census
  supports.
- No four-layer plane algorithm redesign beyond correcting net classification.
- No change to the ONNX contract or the placer's prior integration; the prior
  remains opt-in and unembedded.
- The two boards that exceed the 6M-cell cap remain out of scope; they are
  recorded as known limitations, not fixed here.

## Constraints

- `ferrite` stays dependency-light; use `serde`/`serde_json`, `rand_chacha`
  (already dependencies), and the standard library. No new crates.
- The board model already carries `Pad.layers` and `Segment.width`; use them
  rather than adding parallel state.
- `sinter/boards/` is gitignored, so the manifest references local paths and the
  runner fails with a clear message when a board is missing. The committed
  artifact is the manifest plus the baseline JSON, not the boards.
- `kicad-cli` is available on this machine and is the DRC gate.
- Runtime comparisons are only meaningful on the same machine, run
  single-threaded (one board at a time), with no other build running.

## Approaches

1. **Benchmark, then fix the measured mechanisms (picked).** Build the suite and
   telemetry first, record a baseline, then fix layer-aware pad blocking, pad
   rotation, plane names, and add bounded rip-up. Every step is measured against
   the same suite.
2. **Ordering-only experiment.** Try hardest-first and a few random orders, keep
   the best. Cheapest, but leaves over-blocking and permanent failures untouched;
   it would measure how much of the 32 nets is pure ordering, not fix the router.
3. **Learned ordering/rip-up policy first.** Aligns with the research pointers,
   but there is no recovery loop yet (so almost no action space) and only 32
   failures in 100 boards (thin supervision). Deferred until the router can
   recover and the logs exist.
4. **Source more boards first.** Improves evaluation coverage, especially sparse
   real boards (only 10 under 2% density), but does not change the mechanisms.
   Fold sparse coverage into the suite now; source more later if needed.

Approach 1 is picked because each of its steps targets a defect visible in the
code and in the census, and because it produces the data that approaches 2 and 3
would need.

## Design

### 1. Suite manifest and runner

Board manifests `eval/routing/quick.json` and `eval/routing/full.json`:

```json
{
  "version": 1,
  "board_root": "sinter/boards",
  "boards": [
    {"name": "board_095_000", "class": "known-partial", "notes": "14 unrouted"},
    {"name": "board_027_000", "class": "known-slow", "notes": "80.8 s"},
    {"name": "board_011_000", "class": "sparse", "notes": "few nets"}
  ]
}
```

Classes: `sparse`, `typical`, `dense`, `known-partial`, `known-slow`. Runtime
math rules out one 48-board tier: the 12 partial boards alone took roughly 400 s
in the census, and several typical boards take 30–80 s. Use two manifests:

- `eval/routing/quick.json` — about 12 boards (4 sparse, 4 typical, 4
  known-partial including one slow case), target under 90 s. Used after every
  commit.
- `eval/routing/full.json` — about 30 boards: all 12 known-partial, the 4 slowest
  boards that completed, 10 sparse, and the rest typical, target under 12
  minutes. Used before merging and for promotion.

Board selection derives candidates from the census script. Membership is the
builder's call, recorded with a one-line reason per board. If the recorded
baseline exceeds the target, drop `typical` boards first — never `known-partial`
or `sparse`.

Runner: a `ferrite route-suite` subcommand.

- Inputs: `--manifest`, optional `--baseline`, `--out`, `--layers`, `--no-ml`,
  `--timeout-ms` (default 120 000), `--route-budget-ms` (default 30 000).
- For each board: parse, route a fresh copy, measure wall time, capture the
  extended `RouteReport`.
- Per-board record: class, fully routed, routed/unrouted counts, unrouted net
  names, wirelength, vias, runtime, timed-out flag, telemetry.
- Summary: board counts by outcome, total unrouted nets, total wirelength,
  runtime median/p90/max, and the same broken down by class.
- `--baseline` compares and exits nonzero when: the manifest name does not match
  the baseline's manifest; any board that was fully routed is no longer fully
  routed; total unrouted nets increase; or p90 runtime exceeds 1.5× baseline.
  Wirelength is reported (not gated) because rip-up may legitimately trade
  wirelength for completion; the report shows the delta.
- JSON output is deterministic except for runtime fields; boards are processed
  in manifest order, single-threaded.

Every board is routed from its original file into a scratch copy; the runner
never mutates the source board.

### 2. Failure telemetry

Extend the report (internal struct plus JSON; no ONNX change):

- Per net: name, order index, status, expanded A* cells, closest reachable
  heuristic distance to goal, and failure kind.
- Per board: passes attempted, rips performed, per-pass unrouted count.

Failure kind is derived from the search, not the straight-line probe:

- `start-blocked` / `goal-blocked`: the pad cell or its immediate ring is fully
  blocked on every layer.
- `exhausted`: A* explored the reachable region without reaching the goal.
- `timeout`: the board budget was hit.

There is no A* expansion cap today (`MAX_CELLS` is the board-size limit raised in
`Grid::new`), so there is no `cell-cap` kind.

`closest_reach` stays as a human hint but is no longer the classifier. The census
script groups failures by kind and by distance-from-pad bands (0–1 mm, 1–3 mm,
>3 mm) so the next decision — escape geometry or more search — is evidence-based.

Tests: a fixture where the start is surrounded yields `start-blocked`; a fixture
with an isolated goal yields `goal-blocked`; a walled-off goal yields
`exhausted` with a deterministic expanded count.

### 3. Layer-aware pad blocking

`Grid::paint_rect` gains the pad's layer indices. A pad blocks only the layers it
occupies:

- `*.Cu` blocks every copper layer (typical THT).
- `F.Cu` / `B.Cu` / `In1.Cu` / `In2.Cu` map to their index in `opts.layers`.
- An empty layer list falls back to all layers (current behaviour), which is
  conservative for malformed files.
- Same-net pads are unpainted on exactly the same layers, so a same-net SMD pad
  does not free the opposite layer.

Only copper layers are considered: `*.Cu` and names ending in `.Cu`; mask, paste,
and silkscreen entries in `Pad.layers` are ignored.

Pad rectangles are rotated by the footprint rotation: swap width/height at
90°/270°; other angles keep the axis-aligned bounds (documented approximation).
The rasterizer is left unchanged, including its unrotated pad rectangles: it
feeds an opt-in model, and changing it would alter ONNX inputs outside this
scope. This is a router-correctness fix only.

Because a via is a physical hole, the existing rule stays: a via may not be
placed where either layer is blocked, and an SMD pad still blocks a via at its
centre on its own layer.

Tests (write first):
- A two-layer board with a signal that can only pass under an SMD `F.Cu` pad on
  `B.Cu` routes; the same board with a `*.Cu` pad does not.
- A same-net SMD pad does not open the opposite layer.
- A 90°-rotated footprint with a long rectangular pad blocks the rotated extent,
  not the unrotated one.
- `kicad-cli` DRC passes on the routed fixture and on the sparse A/B boards.

### 4. Plane-net classification

Normalise the net name once: uppercase, strip a leading `+`. Then:

- Grounds (exact): `GND`, `GNDA`, `AGND`, `DGND`, `GNDIO`, `GND_DET`.
- Power (prefix): `3V3`, `5V`, `VCC`, `VDD`, `VBAT`, `VBUS`.

Signal names such as `12V_PROT` are **not** planes; a misclassified plane net
would be skipped by A* and lost silently, so the match stays conservative. This
only affects `Layers::Four`, where plane nets get the fanout-via treatment and
are excluded from A*; two-layer routing is unchanged.

Tests: the normalisation and classification table, including `+5V`, `+3V3`,
`GNDIO`, `12V_PROT`, and an empty name.

### 5. Bounded rip-up and retry

Keep the first pass: greedy, largest-pad-count first, continue after a failure.

Then, while the board is not fully routed, the budget remains, and passes remain:

1. Sort unrouted nets hardest-first (fewest reachable start cells, then pin
   count, then name — deterministic).
2. For the hardest net, identify the nets owning copper within a rip radius of
   its reported closest-reachable cell (default radius 1.5 mm; all nets when the
   radius finds none), and remove their segments and vias via an undo log. Only
   copper added during this `route()` call is rip-able: pre-existing board copper
   (including `--incremental` copper) is never removed, and the undo log records
   each added segment/via with its net so a retry cannot orphan them.
3. Route the failed net first through the freed cells, then re-route the ripped
   nets with an added congestion penalty on cells that were used in the previous
   pass.
4. Stop at `max_passes` (default 3) or when a pass does not reduce the unrouted
   count, and keep the best pass by (unrouted count, then wirelength).

Budget: `--timeout-ms` is the hard per-board wall clock (default 120 s), checked
between nets; `--route-budget-ms` is additional time allowed for retry passes
(default 30 s, checked between passes and between nets, `0` disables retries).
On expiry, finish the current A* call, restore the best-known result, and report
`timeout` telemetry. The suite runs with a 120 s timeout and a 60 s retry budget
so baseline and candidate use the same ceiling.

Determinism: every ordering is total and deterministic; no `HashMap` iteration
feeds a decision; congestion is a vector indexed by cell, not a map. Ripper and
retry counts are recorded.

Tests (write first):
- A three-net fixture where greedy order loses one net and one rip-up pass
  recovers it; the final board routes all three.
- The same seed/budget produces byte-identical routed output across runs.
- A zero retry budget returns the first-pass result with no retries and no
  timeout, without hanging.
- Undo restores the board exactly: after a failed retry, no orphan segments or
  vias from the failed attempt remain.
- Pre-existing copper is never ripped, including under `--incremental`.

### 6. Baseline and gate

Generate `eval/routing/baseline-quick-2026-11-23.json` and
`eval/routing/baseline-full-2026-11-23.json` from unmodified `main` before any
behaviour change, then commit them with the manifests. Each baseline header
records: git commit, `ferrite --version`, manifest name, timeout and budget
values, grid/track/clearance constants, and the exact command. Without those, two
baselines are not comparable.

Promotion gate for each step after the baseline:

- No board regresses from fully routed to partial, and no board regresses from
  completed to timed out.
- Total unrouted nets do not increase; after steps 2 and 4 the target is ≤ 16
  (from 32) with at least 75 of the 81 routable boards fully routed.
- p90 runtime ≤ 1.5× baseline; quick suite under 90 s, full suite under 12 min.
- Sparse A/B boards still route 10/10 and 5/5. These are generated from the
  committed `eval/ab/*.json` designs with `new`, `place --no-ml --seed 7`, then
  `route --no-ml`, exactly as in the dataset-integrity results doc; the boards
  themselves are not committed.
- `kicad-cli` DRC passes on the A/B boards and the routed fixtures.
- `cargo test --release` and `cargo clippy --all-targets` are clean.

Wirelength is reported per board and in total, with the delta from baseline. A
large wirelength regression is a discussion point, not an automatic failure,
because completion is the goal.

### 7. Sequencing

1. Suite, telemetry, baseline. No routing behaviour change. This step makes the
   rest measurable and produces the failure census.
2. Layer-aware pad blocking and rotated pad rectangles. Largest expected payoff.
3. Plane-net classification.
4. Bounded rip-up/retry with budgets.
5. Re-run the census. Only then decide whether escape/neck-down geometry or a
   learned ordering policy is the next project; both stay out of scope here.

Each step is a separate commit with its tests, gated by the suite before the next
step starts.

## Risks

- **Layer-aware blocking can expose DRC violations.** Tracks under an SMD pad are
  legal copper-wise, but courtyard or keepout rules are not modelled. `kicad-cli`
  is the gate; if it fails, restrict unblocking to pads with explicit per-layer
  entries rather than `*.Cu`, and keep the conservative path as a fallback.
- **Rip-up can blow the runtime.** The budget, best-pass retention, and pass cap
  are the mitigation; p90 may still rise, which is why 1.5× is the gate and why
  the default CLI budget is lower than the suite budget.
- **The suite depends on local, gitignored boards.** A fresh clone cannot run it
  until boards are fetched. The runner must fail loudly with the fetch
  instruction, never silently skip boards.
- **Runtime noise.** Use medians and a tolerance, run single-threaded, and do not
  compare across machines.
- **Some losses are physical.** Two-layer routing at 0.1 mm pitch cannot solve
  every board; the target is a large improvement, not 100%.
- **Telemetry can mislead.** `closest_reach` remains a hint; classification uses
  search state. Still, a classified failure is advisory until a human looks at
  the board.
- **Plane classification is a behaviour change.** Misclassifying a signal as a
  plane loses it silently, so the table stays conservative and is tested.

## Left to the Builder

- Exact manifest membership and the one-line reason per board, plus the small
  selection script that derives candidates from the census.
- JSON field names and report layout, consistent with the existing CLI JSON.
- Rip radius, congestion penalty, and pass ordering details.
- Whether the suite runner lives behind a feature flag; it should not be part of
  the default user path.
- Exact timeout defaults, within the stated gates.

## Implementation amendments (2026-11-23)

Three defects the design did not anticipate had to be fixed before retry could
mean anything; all are recorded in the results doc.

1. **Cross-net shorts.** Copper routed earlier in the same call was not in the
   obstacle set, so later nets could route through it. Fixed and pinned by a
   regression test. The baseline was regenerated afterwards.
2. **Edge-inset pads.** Pads inside the 0.3 mm edge inset returned from A*
   immediately (`expanded = 0`). Endpoints are now clamped and bridged to the
   pad with a short stub.
3. **Runaway searches.** With edges clamped, goal-blocked searches expanded up
   to ~10M states (131 s). `RouteOptions.search_cap` bounds one connection at
   5M states, above the 3.9M that successful corpus searches need.

Scope changes forced by the corrected baseline:

- Retry rips only copper added by the current `route()` call and at most the two
  nearest nets. Ripping pre-existing copper is out of scope and needs a product
  decision.
- The design's absolute success targets (≤16 unrouted nets, ≥75/81 boards) were
  measured against a shorting router and are void. The gate is relative to the
  corrected baseline: no board regressions, fewer unrouted nets, p90 ≤ 1.5×,
  no sparse-board regression.
- The DRC check could not run: `kicad-cli` cannot load ferrite's written board.
  This is a pre-existing writer incompatibility, now a blocking next step rather
  than a gate that passes.

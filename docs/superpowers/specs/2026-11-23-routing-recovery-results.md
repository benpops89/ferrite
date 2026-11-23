# Routing Recovery and Benchmark — Results

Date: 2026-11-23
Design: `2026-11-23-routing-recovery-design.md`
Plan: `docs/superpowers/plans/2026-11-23-routing-recovery.md`
Branch: `feat/routing-recovery` (worktree `.worktrees/routing-recovery`)
Baseline commit: `7abcb38` · After commit: `75a148e`

## Verdict

The router is **correct in three respects it was not before**, and the project
now has a reproducible routing benchmark. Completion on the corpus is roughly
flat: full suite 17 → 18 of 30 boards fully routed, 54 → 53 unrouted nets, p90
49.6 s → 48.4 s. The retry pass recovered one board (`board_012`) and one net;
most remaining failures are pads and corridors blocked by **pre-existing** copper
or pad geometry, which this retry deliberately does not rip.

The design's absolute targets (≤16 unrouted nets, ≥75/81 fully routed) were
measured against a router that shorted different nets together and are **void**.
The restated gate is relative: no board regressions, fewer unrouted nets, p90
within 1.5× the corrected baseline, no sparse-board regression.

## Correctness defects found during implementation

1. **Different nets shorted through freshly routed copper.** `route()` built the
   obstacle set once, before routing, and later nets never saw copper routed by
   earlier nets. Evidence: 14 net pairs shared sampled cells on the 12-part A/B
   board, one pair across 194 cells. Fixed by painting each committed path and
   its clearance into the running obstacle set (`Grid::paint_path`), pinned by
   `crossing_nets_do_not_short`.
2. **Pads inside the 0.3 mm edge inset were refused.** A* returned immediately
   (`expanded = 0`), accounting for 14 of 63 failures in the corrected baseline.
   Fixed by clamping endpoints to the nearest routable cell and adding a short
   stub back to the pad centre.
3. **Runaway searches.** Clamping exposed goal-blocked searches expanding ~10M
   states (131 s for one board). Added `RouteOptions.search_cap` at 5M, chosen
   because successful searches in the corpus need up to 3.9M states.
4. **Layer-unaware pads and plane names.** Pads blocked every copper layer, so
   SMD `F.Cu` pads also closed `B.Cu`; `+5V`/`GNDIO` were not treated as planes.

## Benchmark

`ferrite route-suite --manifest <manifest> [--baseline <json>]`. Manifests and
JSON results are committed under `eval/routing/`. Boards live in the gitignored
`sinter/boards/`.

Quick suite (12 boards, iteration gate):

| Metric | Baseline `7abcb38` | After `75a148e` |
| --- | ---: | ---: |
| Fully routed | 8 / 12 | **9 / 12** |
| Unrouted nets | 14 | **13** |
| Median runtime | 707 ms | 677 ms |
| p90 runtime | 2 309 ms | 2 768 ms |
| Max runtime | 77.4 s | 82.2 s |

Full suite (30 boards, promotion gate):

| Metric | Baseline `7abcb38` | After `75a148e` |
| --- | ---: | ---: |
| Fully routed | 17 / 30 | **18 / 30** |
| Unrouted nets | 54 | **53** |
| Median runtime | 3 479 ms | 3 628 ms |
| p90 runtime | 49 587 ms | **48 395 ms** |
| Max runtime | 77.1 s | 79.8 s |

By class, after vs baseline:

| Class | Boards | Fully routed (base → after) | Unrouted nets (base → after) |
| --- | ---: | ---: | ---: |
| `known-partial` | 12 | 2 → 2 | 49 → 49 |
| `known-slow` | 4 | 3 → 3 | 3 → 3 |
| `sparse` | 8 | 8 → 8 | 0 → 0 |
| `typical` | 6 | 4 → 5 | 2 → 1 |

Failure census after: 48 `start-blocked`, 5 `search-cap`, 0 `goal-blocked`,
0 `exhausted`. Thirteen boards entered a retry pass; only `board_012` improved.

## Sparse placement A/B

Both placements use seed 7, `--no-ml`, routed with `--no-ml`:

| Board | Routed | Wirelength | Vias |
| --- | ---: | ---: | ---: |
| 12 parts / 10 nets, 50×40 | **10 / 10** | 130.14 mm | 20 |
| 6 parts / 5 nets, 40×30 | **5 / 5** | 42.99 mm | 4 |

Before the cross-net fix the same placements reported 142.84 mm and 49.91 mm with
zero vias — the lower wirelength came from nets running through each other.

## DRC

Not verified. `kicad-cli` cannot load ferrite's written board (`Expecting
'symbol' … offset 402`), a pre-existing board-writer incompatibility. The gate
cannot pass until that is fixed, so no claim of DRC cleanliness is made here.

## Rulings made

- Ring-based start/goal telemetry was untestable because same-net pads unpaint a
  0.7 mm pocket; classification uses search reach vs pad escape radius instead.
- The pre-existing wall fixture is `Exhausted`, not `GoalBlocked`; a dedicated
  ring fixture covers `GoalBlocked`.
- Layer-aware blocking caused one intermediate regression (`board_024`, one net)
  while fixing two boards; kept and expected retry to recover it. Retry did not.
- Cross-net blocking and edge-inset clamping were added as prerequisites that the
  original plan did not anticipate; both changed the baseline, which was rebuilt.
- Retry rips at most the two nearest nets; ripping four or more cost runtime
  without recovering nets (`board_024` rerouted 26 nets for no gain).
- A synthetic fixture where greedy order loses a net that retry provably recovers
  was not stable; rip mechanics are unit-tested and recovery is measured on the
  corpus.

## Next steps

1. **Pad escape / neck-down** and ripping *pre-existing* copper are the levers
   the 48 `start-blocked` failures point at. Ripping existing copper is a
   product decision, not a tuning change.
2. **Fix the board writer** so `kicad-cli` can load routed output; then DRC
   becomes a real gate.
3. Revisit retry ordering only after (1); the current pass cannot help when the
   blocker predates the run.
4. A learned ordering/rip-up policy now has logs to train on, but the corpus
   failures are structural, not scheduling.

## Reproduction

```bash
cd ferrite
cargo run --release -- route-suite --manifest ../eval/routing/quick.json \
  --baseline ../eval/routing/baseline-quick-2026-11-23.json --no-ml \
  --timeout-ms 120000 --route-budget-ms 60000 --json
cargo run --release -- route-suite --manifest ../eval/routing/full.json \
  --baseline ../eval/routing/baseline-full-2026-11-23.json --no-ml \
  --timeout-ms 120000 --route-budget-ms 60000 --json
```

The baseline files were generated from the pre-retry tree (commit `7abcb38`);
their `header.commit` records that commit. The router that produced them included
the cross-net, edge-inset, and search-cap fixes, but not retry.

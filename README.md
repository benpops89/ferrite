# ferrite

A PCB compiler. The design decisions go in text; `ferrite` owns all the
geometry.

The input is a brief, a bill of materials and a `board.json` netlist naming parts
from a curated bin. The output is a routed KiCad board, a JLCPCB fab package and a
pass/fail verdict from KiCad's own DRC. You never place a footprint by hand, never
drag a track, and never edit a `.kicad_pcb` as text.

## What it does

1. `ferrite init <board>` scaffolds `pcb/<board>/` with a brief, docs, a netlist
   stub, `design/` and `fab/`.
2. `ferrite new` compiles `design/board.json` plus the parts bin into
   `board.kicad_pcb`, the KiCad project file and a human-readable `NETLIST.md`.
3. `ferrite check` proves every pad is either on a net or declared `no_connect`,
   and that no pad is on two nets. This is the class of mistake DRC cannot see.
4. `ferrite place` runs simulated annealing over the unlocked footprints: HPWL,
   courtyard overlap, edge overflow and, when a density prior is available,
   predicted routing congestion.
5. `ferrite route` runs an octilinear negotiated-congestion pathfinder, returning
   `0°`/`45°`/`90°` segments and vias as KiCad primitives. `--staged` routes one
   net at a time (long buses first, then local power) for dense boards.
6. `ferrite gate` runs `kicad-cli pcb drc` and exits non-zero on any short,
   clearance violation, unconnected item or error-level finding.
7. `ferrite export` writes gerbers, Excellon drill, `BOM.csv`, a JLCPCB-template
   `CPL.csv`, a fab README and a dated zip; `ferrite fab` then checks that package
   against the board's footprints, DNP flags and origin.

Every command prints a short human summary and, with `--json`, structured JSON on
stdout, so an agent can read the result instead of scraping prose.

## Requirements

- Rust 1.80 or newer.
- KiCad 8, 9 or 10 with `kicad-cli` on `PATH`. `ferrite` prefers the native binary
  and falls back to `flatpak run --command=kicad-cli org.kicad.KiCad`.
- At runtime, nothing else: no Python, no `libkicad`, no service. Python and `uv`
  are needed only to train the density prior.

## Install

```bash
cargo build --release
./ferrite/target/release/ferrite --help
```

Or `cargo install --path ferrite`.

## Quick start

```bash
ferrite init blink
$EDITOR pcb/blink/design/board.json
```

`init` writes a stub netlist. A complete one is short — three parts, four nets:

```json
{
  "board": { "width_mm": 20, "height_mm": 15, "layers": 2 },
  "parts": [
    { "ref": "SW1", "bin": "sw-tactile", "at": { "x": 10, "y": 7 }, "lock": true },
    { "ref": "R1", "bin": "res-0402-10k" },
    { "ref": "D1", "bin": "led-0603-red" }
  ],
  "nets": [
    { "name": "3V3", "pads": ["SW1.1"] },
    { "name": "SW", "pads": ["SW1.2", "R1.1"] },
    { "name": "LED_A", "pads": ["R1.2", "D1.1"] },
    { "name": "GND", "pads": ["D1.2"] }
  ]
}
```

Then run the pipeline from the workspace root (the directory containing `pcb/`):

```bash
P=pcb/blink
BIN=ferrite/parts   # a distribution ships this as `parts/`

ferrite new    --design $P/design/board.json --bin $BIN --out $P/design/board.kicad_pcb
ferrite check  --design $P/design/board.json --bin $BIN
ferrite place  --in $P/design/board.kicad_pcb --out $P/design/board.kicad_pcb
ferrite route  --in $P/design/board.kicad_pcb --out $P/design/board.kicad_pcb
ferrite gate   --in $P/design/board.kicad_pcb
ferrite export --in $P/design/board.kicad_pcb --out $P/fab/
ferrite fab    --board $P/design/board.kicad_pcb --fab $P/fab/
```

`gate` ends with `DRC clean: 0 errors, 0 unconnected nets`. `export` lists the
files it wrote to `pcb/blink/fab/`. Open the board in KiCad to see the result.

Parts with `at` and `"lock": true` keep that position and rotation: edge
connectors, switches, mounting holes. Parts without `at` are placed. Pins left out
of every net must be listed in `no_connect`; on a USB-C receptacle that means the
second plug orientation's data pins, which is exactly the mistake worth catching
before a fab order.

## Commands

| Command | What it does |
| --- | --- |
| `init <name>` | Scaffold `pcb/<name>/` (`--root` to choose another workspace) |
| `new --design --bin --out` | Netlist + bin → `.kicad_pcb`, `.kicad_pro`, `NETLIST.md` |
| `check --design` | Every pad on a net or `no_connect`; no pad on two nets |
| `place --in [--out]` | Anneal placement (`--warm-start`, `--lock`, `--no-ml`, `--seed`) |
| `route --in [--out]` | Route copper (`--staged`, `--incremental`, `--net`, `--layers`, `--no-ml`) |
| `gate --in` | `kicad-cli` DRC; exit 1 unless clean |
| `export --in --out` | Gerbers, drill, BOM, CPL, README, dated zip |
| `fab --board --fab` | Verify a fab package against the routed board |
| `parts refresh\|search\|stock` | JLCPCB Basic+Preferred catalogue in `~/.cache/ferrite/` |
| `route-suite --manifest` | Batch benchmark, optional DRC and baseline regression gate |
| `export-dataset --in-dir --out-dir` | Rasterize boards to `.npz` tensors for training |
| `skills install` | Install the embedded agent skill |

## The parts bin

The bin is a directory with `parts.json` and `footprints/`, shipped in this
repository as `ferrite/parts/`. Each entry ties a name used in `board.json` to an
LCSC number, a value, a package and a verified `.kicad_mod`:

```json
{
  "name": "usb-c-16p",
  "lcsc": "C165948",
  "value": "TYPE-C-31-M-12",
  "package": "USB-C-SMD-16P",
  "basic": false,
  "footprint": "footprints/usb_c_16p.kicad_mod"
}
```

`ferrite new` only accepts bin names, so a typo cannot turn into a wrong part. To
use something new, add a verified footprint and an entry to the bin first — never
reference a bin entry that has not been parsed. The catalogue commands are for
ordering decisions, not for the design: `parts search` finds Basic parts without
an assembly loading fee, and `parts stock` reads current stock for one LCSC
number.

## The agent skill

The workflow that uses all of this — eight stages from brief to bring-up plan, one
commit and one human review per stage — ships inside the binary as a `SKILL.md`:

```bash
ferrite skills install
```

With a terminal that asks which agent (cross-agent `.agents/`, Claude Code, Cursor)
and whether to install for this project or the whole account. Non-interactively:
`ferrite skills install --target agents|claude|cursor [--global|--local] --yes`.
Re-running it overwrites the file, so upgrading the binary upgrades the skill.

The rule it enforces: a stage is finished when its artifact is on disk and its gate
passes, then you stop for review. Layout is the hard gate — zero shorts, zero
clearance violations, zero unconnected nets, zero error findings — because the next
step is money.

## The density prior

`sinter/` trains a small U-Net that predicts routing congestion from a board
raster, and exports it as ONNX. `ferrite` runs it in-process with `tract-onnx`, so
inference adds no runtime dependency. Both sides share one rasterizer
(`ferrite/src/raster.rs`), which is what keeps training and serving identical: the
model sees a live board exactly as it saw a training one.

Three ways to supply the model, in this order:

1. `--no-ml` — geometry only.
2. `FERRITE_MODEL_PATH=/path/to/congestion_v1.onnx` — try a model without embedding it.
3. `cargo build --release --features ml-asset` — embed `ferrite/assets/congestion_v1.onnx`.

The model is not committed. See [`sinter/README.md`](./sinter/README.md) for the
fetch → rasterize → train → export cycle.

## Repository layout

```text
ferrite/            Rust CLI: parser, writer, rasterizer, placer, router, gates, exporter
  src/pcb/          KiCad s-expression parser and surgical writer
  src/placer.rs     Simulated annealing, escape-lane repair
  src/router.rs     Octilinear pathfinder, negotiated congestion, plane fanout
  parts/            The curated bin: parts.json + verified footprints
  skills/ferrite/   SKILL.md, embedded into the binary at compile time
  tests/            Unit and end-to-end tests with board fixtures
sinter/             Training workspace: fetch boards, train CongestionUNet, export ONNX
eval/               Routing benchmark manifests and recorded results
docs/superpowers/   Design docs, plans and results for each milestone
SPEC.md             The original design document
```

## Development

```bash
cd ferrite && cargo test          # DRC tests skip themselves without kicad-cli
cd sinter  && mise run sync && python -m pytest -q
```

`mise` owns the toolchain and the Python virtualenv; `sinter/mise.toml` creates and
activates `.venv` on entering the directory, so there is nothing to source by hand.

Routing changes are measured, not eyeballed. `route-suite` runs a board manifest
and reports completion, wirelength, via count and runtime percentiles; `--gate` adds
DRC, and `--baseline` fails the run when a board gets worse than a recorded result:

```bash
cd ferrite
cargo run --release -- route-suite --manifest ../eval/routing/clean.json \
    --out /tmp/route.json --gate
```

## Status

- One board has been through the whole pipeline: a 3-key macropad (RP2040, QSPI
  flash, USB-C, 4 layers) that gated at zero shorts, zero clearance violations,
  zero unconnected nets and zero errors, and exported a JLCPCB package. See
  `docs/superpowers/specs/2026-11-25-macropad-results.md`.
- The placer does not yet model fine-pitch escape lanes. Dense QFN boards should pin
  the fine-pitch parts in `board.json` and let `ferrite` route a fixed layout.
- `route --staged` is the strategy that closes dense 4-layer boards; plain `route`
  is for simple two-layer work.
- The CLI is pre-1.0 and will move.

## Further reading

- [`ferrite/skills/ferrite/SKILL.md`](./ferrite/skills/ferrite/SKILL.md) — the current, working procedure. Start here.
- [`SPEC.md`](./SPEC.md) — the original design document. Still the best account of the
  reasoning, though the CLI has moved on since.
- [`sinter/README.md`](./sinter/README.md) — training the density prior.
- [`docs/superpowers/`](./docs/superpowers/) — specs, plans and results per milestone.

## License

MIT. See [`LICENSE`](./LICENSE).

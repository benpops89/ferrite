---
name: ferrite
description: Design a manufacturable PCB for JLCPCB assembly — from a written brief, through parts, netlist, placement, routing and DRC, to gerbers, BOM and pick-and-place. Use whenever the user wants to create, modify, or fab a KiCad board with ferrite.
---

# Building a PCB with ferrite

`ferrite` is a PCB compiler. You (the agent) make the design decisions and write
them down as text; `ferrite` does all the geometry. You never place copper by
hand and you never hand-edit a `.kicad_pcb` file.

## Installing (and updating) this skill

This file ships inside the `ferrite` binary, so it always matches the CLI:

```
ferrite skills install
```

With no flags and a terminal, that asks which agent and whether to install for
this project or the whole user account. Non-interactively:
`ferrite skills install --target agents|claude|cursor [--global|--local] --yes`.
Re-running it overwrites the file, so an upgrade never leaves a stale skill.

## The rule that matters most

**A stage is finished when its artifact is on disk and its gate passes. Then you
stop and ask the human for review.**

Do not run ahead. Do not do stages 05 and 06 in one turn because they are both
"just commands". Every stage ends with a commit and a pause for human review. If a gate
fails, stop there and fix it; never proceed on a red gate.

One commit per stage. Record what you decided in `DECISIONS.md` and what
changed in `CHANGELOG.md` as you go.

## The eight stages

| # | Stage | Artifact on disk | Gate |
| --- | --- | --- | --- |
| in | Brief | `brief.md` | the human's own words |
| 01 | Spec | `docs/SPEC.md` | a budgets section with real numbers |
| 02 | Architecture | `docs/SUBSYSTEMS.md` | a written rationale under every subsystem |
| 03 | Parts | `docs/BOM.md` | every part justified, in the bin, stock checked |
| 04 | Netlist | `design/board.json` + `docs/NETLIST.md` | `ferrite new` compiles it clean |
| 05 | Layout | `design/board.kicad_pcb` | DRC clean: 0 errors, 0 unconnected |
| 06 | Outputs | `fab/` | gerbers, drill, BOM and CPL all on disk |
| 07 | Firmware | `firmware/pins.h` | pin names match the netlist |
| 08 | Dev plan | `docs/DEVPLAN.md` | a written bring-up and test plan |

Stage 05 is the hard gate: `ferrite gate` runs KiCad's own DRC. Nothing moves
past it without zero errors and zero unconnected nets.

## Stage details

### Brief

The human writes `brief.md`: what the board is for, what it connects to, and
what "good" means. You may help them sharpen it, but the words are theirs.
If `brief.md` does not exist, ask them for it — do not invent the product.

### Stage 01 — Spec

Write `docs/SPEC.md`. It must contain a **budgets** section with numbers:
supply voltage and current, board size, layer count, thermal or power limits,
cost ceiling, connector types. "Small" and "cheap" are not budgets.

Gate: every budget has a number and a unit.

### Stage 02 — Architecture

Write `docs/SUBSYSTEMS.md`: the functional blocks (power input, regulation, MCU,
radio, user I/O, connectors, decoupling), what each needs, and why. Under every
subsystem write the rationale — why this regulator, why this module, why this
number of layers.

Gate: no subsystem without a rationale.

### Stage 03 — Parts

Search the curated parts bin first:

```
ferrite parts search <keyword>
```

If a part is not in the bin, search the JLCPCB catalogue and prefer **basic**
parts (no assembly loading fee):

```
ferrite parts search <keyword> --basic-only
ferrite parts stock <LCSC number>
```

Check stock before committing to a part. Write `docs/BOM.md` with, for every
line: reference, value, package, LCSC number, Basic/Extended, assembly stock,
and a one-line justification (why this part, what datasheet numbers it meets).

To use a part that is not in the bin, add it to the bin first: a verified
`.kicad_mod` plus an entry in `parts/parts.json`. Never reference a bin entry
you have not verified parses.

Gate: every part has an LCSC number, is in the bin, and its stock was checked.

### Stage 04 — Netlist

Write `design/board.json`:

```json
{
  "board": { "width_mm": 60, "height_mm": 40, "layers": 2 },
  "parts": [
    { "ref": "J1", "bin": "usb-c-16p", "at": { "x": 2, "y": 18 }, "lock": true },
    { "ref": "U1", "bin": "esp32-wroom-32d" },
    { "ref": "C1", "bin": "cap-0402" }
  ],
  "nets": [
    { "name": "3V3", "pads": ["U1.3V3", "C1.1"] },
    { "name": "GND", "pads": ["J1.GND", "U1.GND", "C1.2"] }
  ]
}
```

- Parts without `at` are placed later by `ferrite place`.
- Parts with `at` and `"lock": true` stay exactly there: edge connectors,
  switches, mounting holes.
- Every pad you name must exist on that footprint.

Compile it:

```
ferrite new --design design/board.json --bin parts/ --out design/board.kicad_pcb
```

This writes the board and `NETLIST.md` (a human-readable connectivity table).
It fails loudly, naming the exact pad, if `board.json` names something that
does not exist.

Gate: `ferrite new` succeeds and the human has reviewed `docs/NETLIST.md`. Ask
them explicitly whether the connections are right and nothing is missing — this
is the stage where a wrong net is cheapest to fix.

### Stage 05 — Layout

```
ferrite place --in design/board.kicad_pcb --out design/board.kicad_pcb --lock J1,SW1
ferrite route --in design/board.kicad_pcb --out design/board.kicad_pcb --layers 2
ferrite gate  --in design/board.kicad_pcb
```

If `ferrite route` reports unrouted nets, it also reports the `(x, y)` of the
cell where it got stuck. Use that: re-run with `--incremental` to add copper,
run `place --warm-start` to nudge nearby passives, or change pin assignments
and go back to stage 04. Do not hand-place traces.

Gate: `ferrite gate` reports 0 DRC errors and 0 unconnected nets. This is the
copper border — nothing proceeds on a red gate.

### Stage 06 — Outputs

```
ferrite export --in design/board.kicad_pcb --out fab/
```

Gate: gerbers, drill file, `BOM.csv` and `CPL.csv` are on disk. Tell the human
the file list and that it is ready to upload to JLCPCB.

### Stage 07 — Firmware

Write `firmware/pins.h` (or the equivalent for the toolchain) with every pin
named after its **net** from the netlist, so firmware and board cannot drift.

Gate: every pin in `pins.h` maps to a real net in `design/board.json`.

### Stage 08 — Dev plan

Write `docs/DEVPLAN.md`: bring-up order (power rails first, check voltages,
then flash, then each peripheral), what to measure, what a failure looks like,
and what to do about it.

Gate: the plan names each rail, each measurement, and its expected value.

## Standing rules

- **Never invent a part that is not in the bin.** Add it to the bin, verified,
  or choose something else.
- **Never invent a part number you cannot justify** from a datasheet or the
  JLCPCB catalogue entry.
- **Never hand-edit the board S-expression.** Every copper change goes through
  `ferrite place` / `ferrite route`, so the design stays reproducible.
- **Never proceed past a red gate.** Stop, report what failed, and ask.
- **Never skip the review pause.** The human is the reviewer for every stage,
  and a fab order costs money.

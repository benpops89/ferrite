# ferrite — 3-Key Macropad (Milestone 2) Design

Date: 2026-11-25
Status: approved 2026-11-25; implemented. The project now lives in the sibling
`../pcb/macropad/` workspace; this document is the process record.
Parent spec: `2026-11-23-manufacturable-boards-design.md` (Milestone 2)
Builds on: `2026-11-23-manufacturable-boards-results.md` (Milestone 1, complete)

## Intent

A real, orderable 3-key vertical macropad produced entirely by
`ferrite new → place → route → gate → export`: RP2040 + USB-C, three MX
switches in Kailh hotswap sockets, QSPI flash, 12 MHz crystal, and a 3.3 V
LDO from USB VBUS. The board is functional, not just DRC-clean: every RP2040
power pin, the QSPI bus, USB, crystal, reset and boot buttons are wired.

## Decisions

- **Hotswap (confirmed 2026-11-25).** Kailh `CPG151101S11` sockets. The MX
  switches are user-supplied and are not a BOM/CPL line: the socket footprint
  carries the switch's mechanical cut-outs, so no separate MX footprint is
  needed.
- **Assembly side.** JLCPCB assembles the front (RP2040, USB-C, flash, LDO,
  crystal, passives). The three hotswap sockets are hand-soldered on the back;
  they are marked `hand_solder` in the design and excluded from BOM/CPL. The
  socket pads are on B.Cu and the footprint stays on F.Cu (ai03 convention), so
  the switch inserts from the front.
- **Routing.** `ferrite route --staged` (or `router::route_staged`) ties GND to
  the plane, then routes one net at a time: QSPI, USB, crystal, keys, LED/RUN/
  BOOTSEL, then 3V3/5V/1V1/CC. Each step sees the previous copper. The default
  single-pass strategy (largest net first) is unchanged; the macropad
  re-baseline moved two benchmark nets because paste apertures are no longer
  routing obstacles and drill keep-outs carry a small rounding margin.
- **Board.** 4 layers, 50 × 90 mm. In1.Cu is a solid GND plane; signals route
  on F.Cu, In2.Cu and B.Cu. Three 1u keys in a vertical column at 19.05 mm
  pitch, centres at (25.0, 30.0), (25.0, 49.05), (25.0, 68.10). USB-C centred
  on the top edge at (25.0, 8.0), opening at y = 0.
  The design is a **fixed layout**: the key column, USB-C and the electronics
  are placed and locked in `../pcb/macropad/design/board.json`; `new` writes
  `(locked yes)` and `place` leaves those footprints alone. This is deliberate — the
  placer still does not model fine-pitch escape lanes, and a fixed layout makes
  the routing result reproducible.
- **GND plane.** `compile` pours GND on In1.Cu; the router does not route GND.
  Every ground pad gets a via (at its fanout stub tip where one exists) and a
  short stub to the plane. `kicad-cli pcb drc --refill-zones` fills the pour;
  `ferrite export` refills the board before plotting so the plane reaches the
  gerbers.
- **Keys direct-wired, no diodes, no matrix.** K1/K2/K3 to GPIO0/1/2 (pins
  2/3/4), other contact to GND; internal pull-ups, active-low. This is the
  parent spec's decision and remains valid for three keys.
- **MCU pin map** (RP2040 QFN-56 datasheet, §5.5.1):
  - IOVDD 1/10/22/33/42/49, USB_VDD 48, ADC_AVDD 43 → 3V3
  - DVDD 23/50 → 1V1 (VREG_VOUT 45); VREG_VIN 44 → 3V3
  - TESTEN 19 → GND; RUN 26 → RESET button to GND
  - QSPI: CS 56, SCLK 52, SD0 53, SD1 55, SD2 54, SD3 51
  - USB: DP 47, DM 46 (27 Ω series)
  - XIN 20 / XOUT 21 + 12 MHz crystal, 33 pF load caps, 1 kΩ XOUT series
  - GPIO0/1/2 (2/3/4) → keys
  - BOOTSEL: 1 kΩ + button from QSPI_SS to GND
- **USB-C.** VBUS → 5V, CC1/CC2 → 5.1 kΩ to GND, both D+ pads (A6/B6) and
  both D− pads (A7/B7) → 27 Ω → RP2040, shield pads → GND. The LED footprint
  is upstream KiCad, where pad 1 is the cathode: `D1.1` → GND, `D1.2` → LED_A.
  No ESD array in v1 (recorded risk).
- **Power.** `XC6206P332MR-G` (SOT-23-3, 200 mA) from 5V to 3V3; 1 µF in/out.
  100 nF at every RP2040 supply pin group, flash, and 3V3 header; 1 µF bulk
  on 3V3 and 5V. 3V3 power LED + 1 kΩ.
- **Flash.** `W25Q128JVSIQ` (SOIC-8 208 mil); WP#/HOLD# are QSPI IO2/IO3
  and connect to QSPI_SD2/SD3 for quad mode; 100 nF.
- **Debug.** No SWD header in v1; flashing via USB BOOTSEL mass storage.
  Recorded as a follow-up, not a blocker.

## New parts

LCSC numbers verified against the live Basic+Preferred catalogue
(`ferrite parts refresh`, 2026-11-25). Footprints from the KiCad 10 library
unless noted.

| bin name | LCSC | part | package | footprint |
| --- | --- | --- | --- | --- |
| `hotswap-kailh-mx` | C2803348 | Kailh CPG151101S11 | SMD | authored from ai03 `MXOnly-1U-Hotswap` (B.Cu pads, F.Cu footprint) |
| `ldo-xc6206-3v3` | C5446 | XC6206P332MR-G | SOT-23-3L | `Package_TO_SOT_SMD:SOT-23-3` |
| `flash-w25q128` | C97521 | W25Q128JVSIQ | SOIC-8-208mil | `Package_SO:SOIC-8_5.3x5.3mm_P1.27mm` |
| `crystal-12mhz-3225` | C9002 | X322512MSB4SI | SMD3225-4P | `Crystal:Crystal_SMD_3225-4Pin_3.2x2.5mm` |
| `res-0603-27r` | C25190 | 27 Ω 1% | 0603 | `Resistor_SMD:R_0603_1608Metric` |
| `res-0402-5k1` | C25905 | 5.1 kΩ 1% | 0402 | existing `r_0402` |
| `res-0402-1k` | C11702 | 1 kΩ 1% | 0402 | existing `r_0402` |
| `cap-0402-1u` | C52923 | 1 µF 25 V X5R | 0402 | existing `c_0402` |
| `cap-0402-33p` | C1562 | 33 pF 50 V C0G | 0402 | existing `c_0402` |

Reused: `rp2040`, `usb-c-16p`, `res-0402-10k`, `cap-0402-100n`,
`led-0603-red`, `sw-tactile` (RESET + BOOTSEL).

## Netlist outline

`5V`, `3V3`, `1V1`, `GND`, `USB_DP`, `USB_DM`, `CC1`, `CC2`, `XIN`, `XOUT`,
`QSPI_CS/SCLK/SD0/SD1/SD2/SD3`, `KEY1/2/3`, `BOOTSEL`, `RESET`, `LED_A`.
Every pad of U1 is either on a net or explicitly no-connect (spare GPIOs);
KiCad DRC unconnected is the gate, so spares stay unconnected by design.

## Feature work this pulled in (shipped)

1. **Design-level `hand_solder` flag** compiles to KiCad's `(attr … dnp)`;
   BOM/CPL generation skips DNP parts.
2. **Fixed-layout support**: `PartSpec.rot` plus the existing `lock`, and pad
   angles rotate with the footprint at compile time.
3. **Hotswap footprint** from ai03 `MX_V2` (MIT), pads 1/2 on B.Cu, NPTH MX
   cut-outs, with a 19.05 mm placement courtyard.
4. **Parts bin** grown with the LDO, flash, crystal, the hotswap socket and the
   new passive values.
5. **Zone generation** for the In1 GND plane, DNP-aware BOM/CPL export, and
   `--refill-zones` in the DRC gate.
6. **Staged routing** (`--staged`) as described above.

## Verification

- `ferrite new → place → route --staged → gate` on the macropad: 0 shorts /
  0 clearance / 0 unconnected, no ignored tests.
- `ferrite export`: gerbers, drill, BOM and CPL; check the sockets are absent
  from BOM/CPL and the front parts carry the right LCSC numbers.
- Board-6 and board-12 acceptance continues to pass.
- Full test suite + clippy clean.
- Human review before ordering: KiCad 3D/gerber check of key alignment,
  USB-C opening, and socket side.

## Risks

- The hotswap footprint is the highest-risk new artefact; it is hand-checked
  against the Kailh drawing and the first-article board is reviewed in KiCad
  before ordering.
- The three sockets are hand-soldered; the order contains the PCB, front
  assembly, and sockets as separate line items.
- No USB ESD array (v1); add `USBLC6-2SC6` if the board proves fragile.
- The placer still does not model fine-pitch escape lanes
  (`2026-11-23-manufacturable-boards-results.md`, follow-up 2); the macropad
  layout is reviewed after placement, and the key column is locked.

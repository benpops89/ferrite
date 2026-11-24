use std::path::Path;

fn compiled_macropad() -> ferrite::pcb::model::Board {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("designs/macropad.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let text = ferrite::compile::compile(&design, &bin).unwrap().board_text;
    ferrite::pcb::model::parse_board(&ferrite::pcb::sexp::parse(&text).unwrap()).unwrap()
}

#[test]
fn rp2040_power_and_qspi_pins_are_wired() {
    let board = compiled_macropad();
    let net = |name: &str| board.nets.iter().find(|n| n.name == name).unwrap().id;
    let pad_net = |fp: &str, pad: &str| {
        board
            .footprints
            .iter()
            .find(|f| f.reference == fp)
            .unwrap()
            .pad(pad)
            .unwrap()
            .net_id
    };
    assert_eq!(pad_net("U1", "1"), net("3V3"));
    assert_eq!(pad_net("U1", "44"), net("3V3"));
    assert_eq!(pad_net("U1", "45"), net("1V1"));
    assert_eq!(pad_net("U1", "56"), net("QSPI_CS"));
    assert_eq!(pad_net("U1", "53"), net("QSPI_SD0"));
    assert_eq!(pad_net("U1", "47"), net("USB_DP_MCU"));
    assert_eq!(pad_net("U1", "20"), net("XIN"));
    assert_eq!(pad_net("K1", "1"), net("KEY1"));
    let k1 = board.footprints.iter().find(|f| f.reference == "K1").unwrap();
    assert!(k1.pad("1").unwrap().layers.iter().any(|l| l == "B.Cu"));
    assert!(k1.dnp, "sockets are hand-soldered");
}

#[test]
fn usb_and_crystal_pins_are_wired() {
    let board = compiled_macropad();
    let net = |name: &str| board.nets.iter().find(|n| n.name == name).unwrap().id;
    let pad_net = |fp: &str, pad: &str| {
        board
            .footprints
            .iter()
            .find(|f| f.reference == fp)
            .unwrap()
            .pad(pad)
            .unwrap()
            .net_id
    };
    assert_eq!(pad_net("J1", "A6"), net("USB_DP"));
    assert_eq!(pad_net("R1", "2"), net("USB_DP_MCU"));
    assert_eq!(pad_net("J1", "A5"), net("CC1"));
    assert_eq!(pad_net("J1", "B5"), net("CC2"));
    assert_eq!(pad_net("Y1", "1"), net("XIN"));
    assert_eq!(pad_net("Y1", "3"), net("XOUT_XTAL"));
    assert_eq!(pad_net("U2", "3"), net("QSPI_SD2"));
    assert_eq!(pad_net("U2", "7"), net("QSPI_SD3"));
    assert_eq!(pad_net("SW1", "1"), net("RUN"));
    assert_eq!(pad_net("SW2", "1"), net("BOOTSEL"));
}

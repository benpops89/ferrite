use std::path::PathBuf;

use ferrite::ml::{DensityModel, NoopModel, OnnxModel};
use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;
use ferrite::placer::{anneal, PlaceOptions};
use ferrite::router::{route, RouteOptions};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn board() -> ferrite::pcb::model::Board {
    let text = std::fs::read_to_string(fixture("two-overlapping.kicad_pcb")).unwrap();
    parse_board(&sexp::parse(&text).unwrap()).unwrap()
}

fn model() -> OnnxModel {
    OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap()
}

#[test]
fn a_model_can_be_passed_to_the_placer() {
    let mut b = board();
    let opts = PlaceOptions {
        lock: vec!["J1".into()],
        seed: 1,
        ..Default::default()
    };
    let report = anneal(&mut b, &opts, Some(&model())).unwrap();
    assert_eq!(report.overlaps, 0);
    // The prior is reported, and it is a real number, not a placeholder.
    assert!(report.hotspot >= 0.0);
}

#[test]
fn no_ml_matches_the_noop_model_exactly() {
    // `--no-ml` must be a true off switch, not "a differently seeded run".
    let opts = PlaceOptions {
        lock: vec!["J1".into()],
        seed: 9,
        no_ml: true,
        ..Default::default()
    };

    let mut with_model = board();
    let mut with_noop = board();
    let a = anneal(&mut with_model, &opts, Some(&model())).unwrap();
    let b = anneal(&mut with_noop, &opts, Some(&NoopModel)).unwrap();

    assert_eq!(a.max_displacement_mm, b.max_displacement_mm);
    for (fa, fb) in with_model.footprints.iter().zip(with_noop.footprints.iter()) {
        assert_eq!(fa.at, fb.at, "{} moved differently with --no-ml", fa.reference);
    }
}

#[test]
fn the_prior_actually_influences_the_placer() {
    // A live model and a zeroed model must not produce byte-identical results.
    let opts = PlaceOptions {
        lock: vec!["J1".into()],
        seed: 4,
        ..Default::default()
    };
    let mut with_model = board();
    let mut with_noop = board();
    anneal(&mut with_model, &opts, Some(&model())).unwrap();
    anneal(&mut with_noop, &opts, Some(&NoopModel)).unwrap();

    let moved = with_model
        .footprints
        .iter()
        .zip(with_noop.footprints.iter())
        .any(|(a, b)| a.at != b.at);
    assert!(moved, "the density prior had no effect on placement at all");
}

#[test]
fn a_model_can_be_passed_to_the_router() {
    let mut b = board();
    let report = route(&mut b, &RouteOptions::default(), Some(&model())).unwrap();
    assert!(report.routed > 0 || !report.unrouted.is_empty());
}

#[test]
fn router_alpha_of_zero_disables_the_bias() {
    let mut with_bias = board();
    let mut without = board();
    let opt_a = RouteOptions {
        alpha: 0.0,
        ..Default::default()
    };
    let a = route(&mut with_bias, &opt_a, Some(&model())).unwrap();
    let b = route(&mut without, &RouteOptions::default(), Some(&NoopModel)).unwrap();
    assert_eq!(a.routed, b.routed);
}

#[test]
fn predict_is_usable_through_the_trait_object() {
    let model: Box<dyn DensityModel> = Box::new(model());
    let heat = model.predict(&vec![0.2f32; 3 * 256 * 256]).unwrap();
    assert_eq!(heat.len(), 256 * 256);
    assert!(heat.iter().all(|v| (0.0..=1.0).contains(v)));
}

#[test]
fn load_model_respects_no_ml() {
    assert!(ferrite::ml::load_model(true).unwrap().is_none());
}

#[test]
fn load_model_can_read_a_model_from_the_environment() {
    // Lets you try a freshly trained model before embedding it.
    std::env::set_var("FERRITE_MODEL_PATH", fixture("congestion_tiny.onnx"));
    let model = ferrite::ml::load_model(false).unwrap();
    std::env::remove_var("FERRITE_MODEL_PATH");
    let model = model.expect("FERRITE_MODEL_PATH should load a model");
    assert_eq!(model.input_len(), 3 * 256 * 256);
}

#[test]
fn load_model_without_an_asset_is_not_an_error() {
    std::env::remove_var("FERRITE_MODEL_PATH");
    // No `ml-asset` feature and no override: the prior is simply unavailable.
    let model = ferrite::ml::load_model(false).unwrap();
    #[cfg(not(feature = "ml-asset"))]
    assert!(model.is_none());
    let _ = model;
}

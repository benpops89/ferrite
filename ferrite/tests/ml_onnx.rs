use std::path::PathBuf;

use ferrite::ml::{DensityModel, OnnxModel};
use ferrite::raster::GRID_SIZE;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn load_f32(path: &PathBuf) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

#[test]
fn loads_the_exported_model() {
    let model = OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap();
    assert_eq!(model.input_len(), 3 * GRID_SIZE * GRID_SIZE);
}

#[test]
fn matches_pytorch_logits_within_1e4() {
    // The gate that matters: tract and PyTorch must agree.
    let model = OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap();
    let input = load_f32(&fixture("tiny_input.bin"));
    let expected = load_f32(&fixture("tiny_expected.bin"));
    assert_eq!(input.len(), 3 * GRID_SIZE * GRID_SIZE);

    // The model exports logits; predict() returns probabilities, so squash the
    // reference the same way before comparing.
    let expected_probs: Vec<f32> = expected.iter().map(|v| 1.0 / (1.0 + (-v).exp())).collect();

    let actual = model.predict(&input).unwrap();
    assert_eq!(actual.len(), GRID_SIZE * GRID_SIZE);

    let max_diff = actual
        .iter()
        .zip(expected_probs.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(max_diff < 1e-4, "tract/PyTorch parity failed: max abs diff {max_diff}");
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn predict_is_fast_enough_for_the_placer() {
    // Inference speed is only meaningful in an optimised build.
    if cfg!(debug_assertions) {
        return;
    }
    let model = OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap();
    let input = vec![0.25f32; 3 * GRID_SIZE * GRID_SIZE];
    // Warm up tract's kernel selection.
    let _ = model.predict(&input).unwrap();
    let start = std::time::Instant::now();
    let heat = model.predict(&input).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(heat.len(), GRID_SIZE * GRID_SIZE);
    // A 256x256 U-Net costs ~170 ms on CPU, not the ~15 ms the first design
    // guessed. That is fine as an occasional prior (the placer refreshes it on a
    // cadence) but it rules out per-step use. Pin it so a regression is noticed.
    assert!(
        elapsed.as_millis() < 400,
        "one inference took {elapsed:?}; the placer's cadence assumes <400ms"
    );
}

#[test]
fn wrong_input_length_is_an_error_not_a_panic() {
    let model = OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap();
    let err = model.predict(&[0.0; 10]).unwrap_err().to_string();
    assert!(err.contains("input"), "got: {err}");
}

#[test]
fn handshake_confirms_the_model_contract() {
    let model = OnnxModel::from_path(&fixture("congestion_tiny.onnx")).unwrap();
    // tract does not preserve ONNX graph names, so check the file itself: if
    // the exporter ever renamed the tensors, these strings would be absent.
    let bytes = std::fs::read(fixture("congestion_tiny.onnx")).unwrap();
    assert!(contains(&bytes, b"board_grid"), "model input is not named board_grid");
    assert!(
        contains(&bytes, b"congestion_logits"),
        "model output is not named congestion_logits"
    );
    assert_eq!(model.input_name(), "board_grid");
    assert_eq!(model.output_name(), "congestion_logits");
}

#[test]
fn embedded_model_is_absent_without_the_feature() {
    // Without `--features ml-asset` the binary must still build and run.
    #[cfg(not(feature = "ml-asset"))]
    assert!(OnnxModel::embedded().is_none());
}

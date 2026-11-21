use ferrite::ml::{hotspot_score, DensityModel, NoopModel};
use ferrite::raster::GRID_SIZE;

#[test]
fn hotspot_scores_above_threshold_only() {
    assert!((hotspot_score(&[0.9, 0.5, 0.8], 0.7) - 0.3).abs() < 1e-6);
}

#[test]
fn hotspot_of_empty_map_is_zero() {
    assert_eq!(hotspot_score(&[], 0.7), 0.0);
    assert_eq!(hotspot_score(&[0.1, 0.2], 0.7), 0.0);
}

#[test]
fn noop_model_predicts_a_zero_heatmap() {
    let heat = NoopModel.predict(&vec![0.0f32; 3 * GRID_SIZE * GRID_SIZE]).unwrap();
    assert_eq!(heat.len(), GRID_SIZE * GRID_SIZE);
    assert!(heat.iter().all(|v| *v == 0.0));
    assert_eq!(hotspot_score(&heat, 0.7), 0.0);
}

#[test]
fn model_is_object_safe() {
    let model: Box<dyn DensityModel> = Box::new(NoopModel);
    assert_eq!(model.predict(&[0.0]).unwrap().len(), GRID_SIZE * GRID_SIZE);
}

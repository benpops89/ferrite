//! The copper-density prior.
//!
//! v1 defines the interface and a no-op implementation. The trained ONNX model
//! (see the `ml-pipeline` plan) plugs in here behind the `ml-asset` feature, so
//! the core compiler always builds and runs without it.

use crate::error::Result;
use crate::raster::GRID_SIZE;

/// Something that predicts where copper will want to live on a board.
pub trait DensityModel: Send + Sync {
    /// One `GRID_SIZE * GRID_SIZE` heatmap in `[0, 1]` for a `(3, 256, 256)` input.
    fn predict(&self, grid: &[f32]) -> Result<Vec<f32>>;
}

/// Used when no model is available, or when `--no-ml` is passed.
pub struct NoopModel;

impl DensityModel for NoopModel {
    fn predict(&self, _grid: &[f32]) -> Result<Vec<f32>> {
        Ok(vec![0.0; GRID_SIZE * GRID_SIZE])
    }
}

/// Sum of `max(0, v - threshold)` over a heatmap: how congested the hot cells are.
pub fn hotspot_score(heat: &[f32], threshold: f32) -> f32 {
    heat.iter()
        .map(|v| (v - threshold).max(0.0))
        .sum::<f32>()
}

/// Build the `(3, GRID_SIZE, GRID_SIZE)` NCHW buffer a model consumes.
pub fn flatten_input(x: &ndarray::Array3<f32>) -> Vec<f32> {
    x.as_standard_layout().iter().copied().collect()
}

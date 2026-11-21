//! The copper-density prior.
//!
//! `OnnxModel` runs the trained model with pure-Rust `tract-onnx`; `NoopModel`
//! is the fallback when no model is embedded or `--no-ml` was passed. The core
//! compiler always builds and runs without a model.

use std::path::Path;

use tract_onnx::prelude::*;

use crate::error::{Error, Result};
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

/// Input tensor shape the model contract fixes.
const INPUT_SHAPE: [usize; 4] = [1, 3, GRID_SIZE, GRID_SIZE];

/// The optimised inference graph tract builds from the ONNX file.
type Plan = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

/// A trained `CongestionUNet` running through `tract-onnx`.
pub struct OnnxModel {
    plan: Plan,
    input_name: String,
    output_name: String,
}

impl OnnxModel {
    /// Build and optimise the inference plan from ONNX bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut reader = std::io::Cursor::new(bytes);
        let proto = tract_onnx::onnx()
            .model_for_read(&mut reader)
            .map_err(|e| Error::msg(format!("cannot read ONNX model: {e}")))?;

        // tract drops ONNX graph tensor names, so these are the contract names
        // the exporter enforces (asserted against the model bytes in tests).
        let input_name = "board_grid".to_string();
        let output_name = "congestion_logits".to_string();

        // Pin the shape: the model must accept exactly what the rasterizer emits.
        let with_shape = proto
            .with_input_fact(0, f32::fact(INPUT_SHAPE).into())
            .map_err(|e| Error::msg(format!("model does not accept {INPUT_SHAPE:?}: {e}")))?;

        let plan = with_shape
            .into_optimized()
            .map_err(|e| Error::msg(format!("cannot optimise ONNX model: {e}")))?
            .into_runnable()
            .map_err(|e| Error::msg(format!("cannot compile ONNX model: {e}")))?;

        Ok(OnnxModel {
            plan,
            input_name,
            output_name,
        })
    }

    pub fn from_path(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .map_err(|e| Error::msg(format!("cannot read {}: {e}", path.display())))?;
        Self::from_bytes(&bytes)
    }

    /// The model compiled into this binary, if the `ml-asset` feature is on.
    pub fn embedded() -> Option<Self> {
        #[cfg(feature = "ml-asset")]
        {
            match crate::model_asset::MODEL_ONNX {
                Some(bytes) => Self::from_bytes(bytes).ok(),
                None => None,
            }
        }
        #[cfg(not(feature = "ml-asset"))]
        {
            None
        }
    }

    pub fn input_name(&self) -> &str {
        &self.input_name
    }

    pub fn output_name(&self) -> &str {
        &self.output_name
    }

    pub fn input_len(&self) -> usize {
        INPUT_SHAPE.iter().product()
    }
}

impl DensityModel for OnnxModel {
    fn predict(&self, grid: &[f32]) -> Result<Vec<f32>> {
        if grid.len() != self.input_len() {
            return Err(Error::msg(format!(
                "model input must have {} values (1x3x{GRID_SIZE}x{GRID_SIZE}), got {}",
                self.input_len(),
                grid.len()
            )));
        }
        // Build the tensor directly from a slice: tract's ndarray major version
        // is not this crate's, so we never hand it an ndarray value.
        let tensor = Tensor::from_shape(&INPUT_SHAPE, grid)
            .map_err(|e| Error::msg(format!("cannot shape model input: {e}")))?;

        let outputs = self
            .plan
            .run(tvec!(tensor.into()))
            .map_err(|e| Error::msg(format!("ONNX inference failed: {e}")))?;

        let first = outputs
            .first()
            .ok_or_else(|| Error::msg("ONNX model produced no output"))?;
        let view = first
            .to_array_view::<f32>()
            .map_err(|e| Error::msg(format!("ONNX output is not f32: {e}")))?;

        // The contract exports logits; sigmoid turns them into a density map.
        Ok(view.iter().map(|v| sigmoid(*v)).collect())
    }
}

fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

/// Load the density prior unless ML is switched off.
///
/// Order: `--no-ml` wins; then `FERRITE_MODEL_PATH`, so a freshly trained model
/// can be tried before it is embedded; then the compiled-in asset.
pub fn load_model(no_ml: bool) -> Result<Option<OnnxModel>> {
    if no_ml {
        return Ok(None);
    }
    if let Ok(path) = std::env::var("FERRITE_MODEL_PATH") {
        let path = Path::new(&path);
        if path.exists() {
            return Ok(Some(OnnxModel::from_path(path)?));
        }
    }
    Ok(OnnxModel::embedded())
}

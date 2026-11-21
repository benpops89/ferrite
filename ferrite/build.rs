//! Resolve the optional density-prior asset at build time.
//!
//! `ml-asset` embeds a trained model. The model is not in the repository (it is
//! produced by `sinter`), so we generate the include here: the feature builds
//! with or without the file present, and `OnnxModel::embedded()` is `None` when
//! it is absent.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let asset = manifest.join("assets").join("congestion_v1.onnx");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("model_asset.rs");
    println!("cargo:rerun-if-changed=assets/congestion_v1.onnx");

    let content = if asset.exists() {
        format!(
            "pub const MODEL_ONNX: Option<&[u8]> = Some(include_bytes!({:?}));\n",
            asset
        )
    } else {
        println!(
            "cargo:warning=ml-asset is enabled but assets/congestion_v1.onnx is missing; \
             the density prior will be unavailable. Run `sinter` and copy the model in, \
             or set FERRITE_MODEL_PATH at runtime."
        );
        "pub const MODEL_ONNX: Option<&[u8]> = None;\n".to_string()
    };
    std::fs::write(out, content).expect("write model_asset.rs");
}

# Model assets

`congestion_v1.onnx` goes here. It is **not** committed: it is produced by
training on real boards (see `../sinter/README.md`) and is a few megabytes.

`ferrite` behaves in three ways, in this order:

1. `--no-ml` — no prior at all.
2. `FERRITE_MODEL_PATH=/path/to/model.onnx` — load that file. Useful for
   trying a freshly trained model before embedding it.
3. `cargo build --features ml-asset` with `congestion_v1.onnx` present in this
   directory — the model is embedded in the binary.

With `ml-asset` enabled but no file here, the build succeeds with a warning and
the prior is simply unavailable; placement and routing still work on geometry
alone.

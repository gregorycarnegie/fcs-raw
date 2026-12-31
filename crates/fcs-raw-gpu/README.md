# fcs-raw-gpu

Finishes the renders of [fcs-raw](https://github.com/gregorycarnegie/fcs-raw) on a graphics card, at most
one 8-bit level from what its `Editor` makes, in 8 or 16 bits or floats, and with the editor itself where
there is no card or it cannot do an edit: `done.fallback` says why.

```rust
let gpu = fcs_raw_gpu::Gpu::new(); // up to 2 seconds: once, early, on another thread
let done = gpu.render_rgb8(&editor, &params, &View::fit(2560), &Control::default())?;
```

[What it does, how fast, and on what it was tried](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/BINDINGS.md#graphics-card).
To try your own: `cargo run --release --example preview -- <file>...`

MIT OR Apache-2.0.

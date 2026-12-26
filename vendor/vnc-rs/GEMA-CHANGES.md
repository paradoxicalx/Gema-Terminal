# Local changes to vnc-rs

Copy of [vnc-rs](https://github.com/HsuJv/vnc-rs) 0.6.1 from crates.io
(commit `24aa0072d7c49b72e30acd0c9f69eee8b2f220a7`), MIT OR Apache-2.0.

What differs from upstream:

- `src/codec/zlib.rs`: `ZlibReader` inflates into a 16 KiB buffer. Upstream calls
  the decompressor for every pixel, which took about 0.1 s per Full HD screen.
- `src/codec/zrle.rs`: `push_pixel` copies 4-byte pixels with a fixed size.
- `Cargo.toml`: normalised by crates.io; the dev-dependencies used only by the
  README example and the release profile are removed, and clippy is turned off.
- `rustfmt.toml` turns formatting off; CI files and `Cargo.lock` are left out.

To update: copy the new release here and apply the two codec changes again, then run
`cargo test -p vnc-rs --lib --tests`. When
upstream reads in blocks itself, delete this directory and the
`[patch.crates-io]` entry (and workspace member) in the root `Cargo.toml`.

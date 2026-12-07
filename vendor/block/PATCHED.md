# block 0.1.6, patched

A copy of [block 0.1.6](https://github.com/SSheldon/rust-block) (MIT license, © Steven
Sheldon), used in place of the crates.io release through `[patch.crates-io]` in the workspace
`Cargo.toml`.

**Why:** block 0.1.6 declares `extern { static _NSConcreteStackBlock: Class; }` with
`enum Class {}`, an uninhabited type. Rust warns that this "will be rejected by a future
version of Rust" (rust-lang/rust#74840), and block is no longer maintained. It reaches this
project through stem splitting: demucs-core → burn 0.20 → cubecl → wgpu 26 → wgpu-hal → metal
0.32 → block.

**The change:** `Class` is an opaque `#[repr(C)] struct Class { _private: [u8; 0] }`, the usual
sound way to name a foreign type. Its `extern` items also spell out the `"C"` ABI they always had (a bare `extern` is deprecated), so a build shows no warnings from it. Nothing else differs (the dev-dependency on the upstream
repository's `test_utils` helper is dropped, as it is not part of the published crate).

**Remove this** (the folder and the `[patch.crates-io]` entry) once burn and wgpu are upgraded
to versions that no longer use the `metal` crate.

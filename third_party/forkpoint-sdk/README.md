# Forkpoint SDK

The Forkpoint firmware SDK, through which the reference application and the OpenBSW
libraries report properties (assertions) to Forkpoint's deterministic virtual MCU when
built with `BUILD_FORKPOINT=ON`. Without that option the C macros compile to nothing
and the Rust crate's calls compile out, so production builds are unchanged.

- Source: [Forkpoint](https://github.com/misttech/forkpoint), `sdk/c/include/forkpoint`
  and `sdk/rust/forkpoint`, at the revision `9320f7d` (SDK last changed in `7f07dfd`).
- License: Mist Tecnologia LTDA, as the files' headers say.
- Local changes: `rust/forkpoint/Cargo.toml` names this repository's Rust workspace
  (`rust/`) instead of Forkpoint's, and `rust/forkpoint/rustfmt.toml` carries Forkpoint's
  formatter settings, so that `cargo fmt` in that workspace leaves the sources as they
  are. The sources are unchanged.

To refresh it, copy the two headers and the crate's `src/` and `Cargo.toml` from one
Forkpoint revision, keep the local change, and update the revision above.

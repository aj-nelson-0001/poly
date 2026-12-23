# TODO

## Backends / target languages

- [x] Add **Goose** to the list of target languages (previously Rust, C, assembly, and JavaScript). The Goose backend
  (`poly-goose-codegen`, `--target goose`, `#goose` blocks, `extern goose fn` declarations) is implemented; the target
  lists in `README.md`, `POLY_SPEC_v2.md`, `POLY_DOCUMENTATION_INDEX.md`, and `compiler/crates/poly-cli/src/main.rs`
  now include it, and its backend document is `POLY_GOOSE_BLOCKS.md`.
- [x] Add the **SUBLEQ** backend (`poly-subleq-codegen`, `--target subleq`, `#subleq` blocks, embedded VM). Its backend
  document is `POLY_SUBLEQ_BLOCKS.md`.
- [x] Add the **Rattle** target (`poly-rattle-codegen`, `--target rattle`, `#rattle` blocks, `extern rattle fn`). Its
  backend document is `POLY_RATTLE_BLOCKS.md`.

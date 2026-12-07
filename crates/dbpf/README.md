# oh-dbpf

Reads DBPF 2.0 packages and their RefPack resources. `PackageWriter` generates synthetic packages from caller-provided TGI keys and byte slices.

## Fuzz targets

Install a nightly Rust toolchain and [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz/setup.html). From the repository root, build both targets or run bounded local sessions.

On Windows, use the x64 Visual Studio developer shell so the MSVC AddressSanitizer runtime is on `PATH`.

```sh
cargo +nightly fuzz build --fuzz-dir crates/dbpf/fuzz
cargo +nightly fuzz run --fuzz-dir crates/dbpf/fuzz package -- -max_total_time=60
cargo +nightly fuzz run --fuzz-dir crates/dbpf/fuzz refpack -- -max_total_time=60
```

The targets cover `Package::from_slice` and `refpack::decompress`. The fuzz workspace does not participate in normal workspace builds or CI. Use generated inputs for any seed corpus.

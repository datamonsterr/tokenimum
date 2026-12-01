# VERIFY rs-serde-json-wtf8

Repo https://github.com/serde-rs/json (MIT OR Apache-2.0), base `236cc8247d32a5cb337850d75f68265fdb4bc14e`, fix `96ae60445df67f6903b53b2fcfe1d60f3bd8f778` (Correct WTF-8 parsing). Shape: fix, history policy `squash`.

Procedure (`node benchmarks/clairic-clef/tasks/verify.js rs-serde-json-wtf8 2`, run on a `cp -a` copy of `~/.cache/chisle-bench/templates/rs-serde-json-wtf8`; `gold.patch` = the fix commit's non-test changes):

1. base, hidden files at base version: `suite_cmd` -> exit 0
2. base + hidden files from `hidden/`: `hidden_cmd` -> exit != 0
3. base + `gold.patch`, hidden files at base version: `suite_cmd` -> exit 0
4. base + `gold.patch` + hidden files: `hidden_cmd` -> exit 0

All four checks passed in both of 2 rounds (fresh `git checkout`/`git clean` between steps).

- suite_cmd: `cargo test --offline --features raw_value --lib --test test --test debug --test lexical --test map --test regression --test stream -- --skip test_byte_buf_de_lone_surrogate && cargo test --offline --features raw_value --doc && cargo test --offline --all-features --lib --test test --test debug --test lexical --test map --test regression --test stream -- --skip test_byte_buf_de_lone_surrogate`
- hidden_cmd: `cargo test --offline --features raw_value --test test`
- env: `{"CARGO_TARGET_DIR": "target", "RUSTC_WRAPPER": ""}`
- Suite tests: 393 passed (default+raw_value tests, doctests, then --all-features pass)
- Suite wall time: ~7.7 s warm (first run in a copy ~15 s)
- Hidden tests: base: 2 failed (test_byte_buf_de_invalid_surrogates, test_byte_buf_de_surrogate_pair); fix: 82 passed; ~2 s
- Template size: 711 MB (target 600 MB + vendor ~45 MB, serde_json removed from vendor and patched to the repo path)
- Why noisy: Cargo compile/test output across 7 test binaries x 2 feature sets plus doctests, ~30 rustc warnings per build.
- Notes: Needs env CARGO_TARGET_DIR=target and RUSTC_WRAPPER="" (host ~/.cargo/config.toml sets a global target-dir and sccache); crates are vendored (vendor/ + .cargo/config.toml, both git-excluded) so builds are offline; copying the template keeps target/ valid (first cargo test in a copy ~2 s). compiletest (trybuild UI) is excluded because it depends on rustc diagnostics text. The old test test_byte_buf_de_lone_surrogate is skipped in suite_cmd (the fix commit rewrote it).

# mldsa-native, for ML-DSA

[mldsa-native](https://github.com/pq-code-package/mldsa-native) **2.1.0** (commit `c9999d77599a9f0f0281ad745ad59a83f177b22c`): ML-DSA (FIPS 204), signatures that hold against quantum computers. C and hand-written ARM and Intel assembly from the Post-Quantum Cryptography Alliance (Linux Foundation), checked by machine: the C can't read or write out of bounds or overflow a number (CBMC), and the assembly computes what it should (HOL Light). Licence: Apache-2.0, ISC or MIT; BinX uses it under Apache-2.0 ([LICENSE](LICENSE)).

BinX uses it for `crypto.mldsa44_*`, `crypto.mldsa65_*` and `crypto.mldsa87_*` ([`../quantum.c`](../quantum.c)).

Its files are unchanged. Left out: the code for processors BinX doesn't run on (`src/native/rv32im`, `src/fips202/native/armv81m`). BinX's own files here are `mldsa.c` and `mldsa_asm.S`, which include the library's; its settings are in [`../mldsa_config.h`](../mldsa_config.h). On Intel, the AVX2 code is used where the processor has it.

## Updating

Copy `mldsa/mldsa_native.c`, `mldsa_native.h`, `mldsa_native_asm.S`, `src/` and `LICENSE` from the new release, take out the two folders above, change the version here and in `src/sbom.rs`, and run `cargo test --release --test quantum` on every platform.

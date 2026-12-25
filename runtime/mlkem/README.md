# mlkem-native, for ML-KEM

[mlkem-native](https://github.com/pq-code-package/mlkem-native) **2.1.0** (commit `4d69d6b0358e678e3a694ea1bb8404a41770f68e`): ML-KEM (FIPS 203), the key exchange that holds against quantum computers. C and hand-written ARM and Intel assembly from the Post-Quantum Cryptography Alliance (Linux Foundation), checked by machine: the C can't read or write out of bounds or overflow a number (CBMC), and the assembly computes what it should (HOL Light). Licence: Apache-2.0, ISC or MIT; BinX uses it under Apache-2.0 ([LICENSE](LICENSE)).

BinX uses it for the TLS key exchange X25519MLKEM768 ([`../tls_hybrid.c`](../tls_hybrid.c)) and `crypto.mlkem768_*` and `crypto.mlkem1024_*` ([`../quantum.c`](../quantum.c)).

Its files are unchanged. Left out: the code for processors BinX doesn't run on (`src/native/ppc64le`, `src/native/riscv64`, `src/fips202/native/armv81m`). BinX's own files here are `mlkem.c` and `mlkem_asm.S`, which include the library's; its settings are in [`../mlkem_config.h`](../mlkem_config.h). On Intel, the AVX2 code is used where the processor has it.

## Updating

Copy `mlkem/mlkem_native.c`, `mlkem_native.h`, `mlkem_native_asm.S`, `src/` and `LICENSE` from the new release, take out the three folders above, change the version here and in `src/sbom.rs`, and run `cargo test --release --test quantum` on every platform.

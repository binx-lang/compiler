/*
  BinX's settings for mlkem-native (MLK_CONFIG_FILE), instead of its own
  mlkem_native_config.h.

  ML-KEM-768 and ML-KEM-1024, with the hand-written ARM and Intel code. The
  random bytes come from the caller (the *_derand functions), so there is one
  source of randomness in a program: BinX's.
*/
#ifndef BX_MLKEM_CONFIG_H
#define BX_MLKEM_CONFIG_H

#define MLK_CONFIG_NAMESPACE_PREFIX bx_mlkem
#define MLK_CONFIG_MULTILEVEL_BUILD
#define MLK_CONFIG_NO_RANDOMIZED_API
#define MLK_CONFIG_USE_NATIVE_BACKEND_ARITH
#define MLK_CONFIG_ARITH_BACKEND_FILE "native/meta.h"
#define MLK_CONFIG_USE_NATIVE_BACKEND_FIPS202
#define MLK_CONFIG_FIPS202_BACKEND_FILE "fips202/native/auto.h"

// Which processor this is, asked when the program runs: the executable may
// have been built on another machine. Every 64-bit ARM has NEON. The ARM
// SHA-3 code is only there when the compiler targets a processor that has it.
#define MLK_CONFIG_CUSTOM_CAPABILITY_FUNC
#if !defined(__ASSEMBLER__)
#include "mlkem/src/sys.h"
static MLK_INLINE int mlk_sys_check_capability(mlk_sys_cap cap) {
#if defined(__x86_64__)
    return cap == MLK_SYS_CAP_X86_64_AVX2 && __builtin_cpu_supports("avx2") && __builtin_cpu_supports("bmi2");
#else
    return cap == MLK_SYS_CAP_AARCH64_NEON || cap == MLK_SYS_CAP_AARCH64_SHA3;
#endif
}
#endif

#endif

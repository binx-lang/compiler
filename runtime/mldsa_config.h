/*
  BinX's settings for mldsa-native (MLD_CONFIG_FILE), instead of its own
  mldsa_native_config.h: the three levels, with the hand-written ARM and
  Intel code. The random bytes come from the caller, as for mlkem_config.h.
*/
#ifndef BX_MLDSA_CONFIG_H
#define BX_MLDSA_CONFIG_H

#define MLD_CONFIG_NAMESPACE_PREFIX bx_mldsa
#define MLD_CONFIG_MULTILEVEL_BUILD
#define MLD_CONFIG_NO_RANDOMIZED_API
#define MLD_CONFIG_USE_NATIVE_BACKEND_ARITH
#define MLD_CONFIG_ARITH_BACKEND_FILE "native/meta.h"
#define MLD_CONFIG_USE_NATIVE_BACKEND_FIPS202
#define MLD_CONFIG_FIPS202_BACKEND_FILE "fips202/native/auto.h"

// Which processor this is, asked when the program runs (see mlkem_config.h).
#define MLD_CONFIG_CUSTOM_CAPABILITY_FUNC
#if !defined(__ASSEMBLER__)
#include "mldsa/src/sys.h"
static MLD_INLINE int mld_sys_check_capability(mld_sys_cap cap) {
#if defined(__x86_64__)
    return cap == MLD_SYS_CAP_X86_64_AVX2 && __builtin_cpu_supports("avx2") && __builtin_cpu_supports("bmi2");
#else
    return cap == MLD_SYS_CAP_AARCH64_NEON || cap == MLD_SYS_CAP_AARCH64_SHA3;
#endif
}
#endif

#endif

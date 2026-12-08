// Thin C-ABI shim compiling 20 unmodified matched C++ functions directly from `oras-decomp`
// so `eonrs-diff` can run them on the exact same randomized guest memory & inputs as our
// lifted ARMv6K Rust functions.

#include <stdint.h>
#include "types.h"

#include "src/DllBattle/unsorted/f_DllBattle_000502EC.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_000A748C.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_00015D64.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_000CDEFC.cpp"
#include "src/DllField/unsorted/f_DllField_000D9E8C.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_0004660C.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_0004F578.cpp"
#include "src/DllField/unsorted/f_DllField_000152A4.cpp"
#include "src/DllField/unsorted/f_DllField_000271B0.cpp"
#include "src/DllField/unsorted/f_DllField_000871F4.cpp"
#include "src/DllField/unsorted/f_DllField_0008AED4.cpp"
#include "src/DllField/unsorted/f_DllField_000D8E40.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_00003ED0.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_0002BE58.cpp"
#include "src/DllField/unsorted/f_DllField_00026BCC.cpp"
#include "src/DllField/unsorted/f_DllField_00037B0C.cpp"
#include "src/DllField/unsorted/f_DllField_00039808.cpp"
#include "src/DllField/unsorted/f_DllField_0007F2E8.cpp"
#include "src/DllBattle/unsorted/f_DllBattle_000508A8.cpp"
#include "src/DllField/unsorted/f_DllField_000E5E98.cpp"

extern "C" {

u32 cpp_f_DllBattle_000502EC(u32 value) {
    return f_DllBattle_000502EC(value);
}

s32 cpp_f_DllBattle_000A748C(s32 a, s32 b) {
    return f_DllBattle_000A748C(a, b);
}

u32 cpp_f_DllBattle_00015D64(s32 value) {
    return f_DllBattle_00015D64(value) ? 1u : 0u;
}

u32 cpp_f_DllBattle_000CDEFC(u32 a, u32 b, u32 kind, u32 d, u32 id) {
    return f_DllBattle_000CDEFC(a, b, kind, d, id) ? 1u : 0u;
}

u32 cpp_f_DllField_000D9E8C(void) {
    return f_DllField_000D9E8C();
}

void cpp_f_DllBattle_0004660C(void* obj) {
    reinterpret_cast<Unk_0004660C*>(obj)->f_DllBattle_0004660C();
}

u32 cpp_f_DllBattle_0004F578(void* obj) {
    return reinterpret_cast<Unk_0004F578*>(obj)->f_DllBattle_0004F578();
}

void cpp_f_DllField_000152A4(void* obj) {
    reinterpret_cast<Unk_000152A4*>(obj)->f_DllField_000152A4();
}

void cpp_f_DllField_000271B0(void* obj) {
    reinterpret_cast<Unk_000271B0*>(obj)->f_DllField_000271B0();
}

void cpp_f_DllField_000871F4(void* obj, u32 on) {
    reinterpret_cast<Unk_000871F4*>(obj)->f_DllField_000871F4(on != 0);
}

u32 cpp_f_DllField_0008AED4(void* obj, s32 i) {
    return reinterpret_cast<Unk_0008AED4*>(obj)->f_DllField_0008AED4(i);
}

void cpp_f_DllField_000D8E40(void* obj) {
    reinterpret_cast<Unk_000D8E40*>(obj)->f_DllField_000D8E40();
}

void cpp_f_DllBattle_00003ED0(void* obj) {
    reinterpret_cast<Unk_00003ED0*>(obj)->f_DllBattle_00003ED0();
}

u32 cpp_f_DllBattle_0002BE58(void* obj) {
    return reinterpret_cast<Unk_0002BE58*>(obj)->f_DllBattle_0002BE58() ? 1u : 0u;
}

void cpp_f_DllField_00026BCC(void* obj) {
    reinterpret_cast<Unk_00026BCC*>(obj)->f_DllField_00026BCC();
}

void cpp_f_DllField_00037B0C(void* obj) {
    reinterpret_cast<Unk_00037B0C*>(obj)->f_DllField_00037B0C();
}

void cpp_f_DllField_00039808(void* obj, u32 on) {
    reinterpret_cast<Unk_00039808*>(obj)->f_DllField_00039808(on != 0);
}

u32 cpp_f_DllField_0007F2E8(void* obj) {
    return reinterpret_cast<Unk_0007F2E8*>(obj)->f_DllField_0007F2E8() ? 1u : 0u;
}

void cpp_f_DllBattle_000508A8(void* obj) {
    reinterpret_cast<Unk_000508A8*>(obj)->f_DllBattle_000508A8();
}

u32 cpp_f_DllField_000E5E98(void* obj, s32 i) {
    return reinterpret_cast<Unk_000E5E98*>(obj)->f_DllField_000E5E98(i);
}

} // extern "C"

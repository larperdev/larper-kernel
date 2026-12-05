#include "cpp_compat.h"
#include <cstddef>
#include <string>
#include <bits/basic_string.tcc>

extern "C" void *malloc(size_t);
extern "C" void free(void *);
extern "C" long write(int, const void *, unsigned long);
extern "C" int printf(const char *, ...);

extern "C" [[noreturn]] void abort(void) {
    __asm__ volatile("movq $2, %rax; movq $127, %rdi; int $0x80");
    for (;;)
        __asm__ volatile("hlt");
}

void *operator new(size_t size) {
    void *pointer = malloc(size ? size : 1);
    if (!pointer)
        abort();
    return pointer;
}

void *operator new[](size_t size) {
    return operator new(size);
}

void operator delete(void *pointer) noexcept {
    free(pointer);
}

void operator delete[](void *pointer) noexcept {
    free(pointer);
}

void operator delete(void *pointer, size_t) noexcept {
    free(pointer);
}

void operator delete[](void *pointer, size_t) noexcept {
    free(pointer);
}

namespace std {
[[noreturn]] void __throw_length_error(const char *) {
    abort();
}
[[noreturn]] void __throw_bad_alloc() {
    abort();
}
[[noreturn]] void __throw_bad_array_new_length() {
    abort();
}
[[noreturn]] void __throw_logic_error(const char *) {
    abort();
}
[[noreturn]] void __throw_out_of_range(const char *) {
    abort();
}
[[noreturn]] void __throw_out_of_range_fmt(const char *, ...) {
    abort();
}
[[noreturn]] void __throw_invalid_argument(const char *) {
    abort();
}
[[noreturn]] void __throw_runtime_error(const char *) {
    abort();
}
[[noreturn]] void __throw_bad_function_call() {
    abort();
}
[[noreturn]] void __throw_ios_failure(const char *, int) {
    abort();
}
[[noreturn]] void __throw_domain_error(const char *) {
    abort();
}
[[noreturn]] void __throw_range_error(const char *) {
    abort();
}
[[noreturn]] void __throw_overflow_error(const char *) {
    abort();
}
[[noreturn]] void __throw_underflow_error(const char *) {
    abort();
}
[[noreturn]] void __throw_bad_optional_access() {
    abort();
}
} // namespace std

extern "C" void __cxa_pure_virtual(void) {
    abort();
}

extern "C" int __cxa_atexit(void (*)(void *), void *, void *) {
    return 0;
}

extern "C" int __cxa_guard_acquire(unsigned long long *guard) {
    return *guard == 0;
}

extern "C" void __cxa_guard_release(unsigned long long *guard) {
    *guard = 1;
}

extern "C" void __cxa_guard_abort(unsigned long long *) {}

void *__dso_handle = nullptr;

template class std::basic_string<char>;

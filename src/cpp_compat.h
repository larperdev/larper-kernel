// libstdc++ hides its -fno-exceptions throw helpers when _GLIBCXX_HOSTED is 0.
// Declare the subset our embedded STL use needs before including the headers.
#ifndef LARPER_CPP_COMPAT_H
#define LARPER_CPP_COMPAT_H

namespace std {
[[noreturn]] void __throw_length_error(const char *);
[[noreturn]] void __throw_bad_alloc();
[[noreturn]] void __throw_bad_array_new_length();
[[noreturn]] void __throw_logic_error(const char *);
[[noreturn]] void __throw_out_of_range(const char *);
[[noreturn]] void __throw_out_of_range_fmt(const char *, ...);
[[noreturn]] void __throw_invalid_argument(const char *);
[[noreturn]] void __throw_runtime_error(const char *);
[[noreturn]] void __throw_domain_error(const char *);
[[noreturn]] void __throw_range_error(const char *);
[[noreturn]] void __throw_overflow_error(const char *);
[[noreturn]] void __throw_underflow_error(const char *);
[[noreturn]] void __throw_bad_optional_access();
extern "C" {
long strtol(const char *, char **, int);
long long strtoll(const char *, char **, int);
unsigned long strtoul(const char *, char **, int);
unsigned long long strtoull(const char *, char **, int);
float strtof(const char *, char **);
double strtod(const char *, char **);
long double strtold(const char *, char **);
}
} // namespace std

#endif

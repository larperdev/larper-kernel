typedef unsigned long size_t;
typedef __builtin_va_list va_list;

#define SYS_EXIT 2
#define SYS_WRITE 1
#define SYS_MMAP 10
#define SYS_OPEN 11
#define SYS_READ 12
#define SYS_WRITE_FD 13
#define SYS_CLOSE 14
#define SYS_CHANNEL_CREATE 15
#define SYS_CHANNEL_SEND 16
#define SYS_CHANNEL_RECV 17
#define SYS_CHANNEL_CLOSE 18
#define SYS_SERVICE_REGISTER 19
#define SYS_SERVICE_LOOKUP 20
#define SYS_DEBUG_WRITE 24
#define SYS_THREAD_CREATE 25
#define SYS_THREAD_PARK 26
#define SYS_THREAD_UNPARK 27
#define SYS_CPU_COUNT 28
#define SYS_SLEEP 31
#define SYS_YIELD 8

static inline long syscall1(long number, long a) {
    long result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(a)
                     : "rcx", "r11", "memory");
    return result;
}

static inline long syscall3(long number, long a, long b, long c) {
    long result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(a), "S"(b), "d"(c)
                     : "rcx", "r11", "memory");
    return result;
}

void *memcpy(void *destination, const void *source, size_t count) {
    unsigned char *d = destination;
    const unsigned char *s = source;
    for (size_t i = 0; i < count; i++)
        d[i] = s[i];
    return destination;
}

void *memset(void *destination, int value, size_t count) {
    unsigned char *d = destination;
    for (size_t i = 0; i < count; i++)
        d[i] = (unsigned char)value;
    return destination;
}

void *memmove(void *destination, const void *source, size_t count) {
    unsigned char *d = destination;
    const unsigned char *s = source;
    if (d < s) {
        for (size_t i = 0; i < count; i++)
            d[i] = s[i];
    } else {
        for (size_t i = count; i > 0; i--)
            d[i - 1] = s[i - 1];
    }
    return destination;
}

void *memchr(const void *memory, int value, size_t count) {
    const unsigned char *bytes = memory;
    for (size_t i = 0; i < count; i++) {
        if (bytes[i] == (unsigned char)value)
            return (void *)(bytes + i);
    }
    return 0;
}

int memcmp(const void *left, const void *right, size_t count) {
    const unsigned char *a = left;
    const unsigned char *b = right;
    for (size_t i = 0; i < count; i++) {
        if (a[i] != b[i])
            return (int)a[i] - (int)b[i];
    }
    return 0;
}

size_t strlen(const char *text) {
    size_t length = 0;
    while (text[length])
        length++;
    return length;
}

int open(const char *path, int flags) {
    (void)flags;
    return (int)syscall3(SYS_OPEN, (long)path, (long)strlen(path), 0);
}

long read(int fd, void *buffer, size_t length) {
    return syscall3(SYS_READ, fd, (long)buffer, (long)length);
}

long write(int fd, const void *buffer, size_t length) {
    return syscall3(SYS_WRITE_FD, fd, (long)buffer, (long)length);
}

int close(int fd) {
    long result = syscall1(SYS_CLOSE, fd);
    return (int)result;
}

long channel_create(void) {
    return syscall1(SYS_CHANNEL_CREATE, 0);
}

long channel_send(long channel, const void *buffer, size_t length) {
    return syscall3(SYS_CHANNEL_SEND, channel, (long)buffer, (long)length);
}

long channel_recv(long channel, void *buffer, size_t capacity) {
    return syscall3(SYS_CHANNEL_RECV, channel, (long)buffer, (long)capacity);
}

long channel_close(long channel) {
    return syscall1(SYS_CHANNEL_CLOSE, channel);
}

long service_register(const char *name, long channel) {
    return syscall3(SYS_SERVICE_REGISTER, (long)name, (long)strlen(name), channel);
}

long service_lookup(const char *name) {
    return syscall3(SYS_SERVICE_LOOKUP, (long)name, (long)strlen(name), 0);
}

long debug_write(const char *buffer, size_t length) {
    return syscall3(SYS_DEBUG_WRITE, (long)buffer, (long)length, 0);
}

void task_yield(void) {
    syscall1(SYS_YIELD, 0);
}

void sleep_ticks(long ticks) {
    syscall1(SYS_SLEEP, ticks);
}

long thread_create(void (*entry)(void *), void *argument) {
    return syscall3(SYS_THREAD_CREATE, (long)entry, (long)argument, 0);
}

long thread_park(void) {
    return syscall1(SYS_THREAD_PARK, 0);
}

long thread_unpark(long id) {
    return syscall1(SYS_THREAD_UNPARK, id);
}

long cpu_count(void) {
    return syscall1(SYS_CPU_COUNT, 0);
}

void *mmap(size_t length) {
    unsigned long result = (unsigned long)syscall1(SYS_MMAP, (long)length);
    if (result == ~0UL)
        return 0;
    return (void *)result;
}

static unsigned char *heap_base;
static size_t heap_used;
static size_t heap_size;
static volatile int heap_lock;

// The user heap window in src/user.rs is 2 GiB.  Map it in chunks so a
// 64-thread Stockfish pool can allocate ~17 MiB of worker state per thread
// without reserving every frame at startup.
#define HEAP_INITIAL (320UL * 1024 * 1024)
#define HEAP_GROWTH (128UL * 1024 * 1024)
#define HEAP_LIMIT (2048UL * 1024 * 1024)

static int heap_map(size_t length) {
    void *base = mmap(length);
    if (!base)
        return 0;
    if (heap_base && (unsigned char *)base != heap_base + heap_size)
        return 0;
    if (!heap_base)
        heap_base = base;
    heap_size += length;
    return 1;
}

void *malloc(size_t size) {
    while (__atomic_test_and_set(&heap_lock, __ATOMIC_ACQUIRE)) {
    }
    if (!heap_base) {
        if (!heap_map(HEAP_INITIAL) && !heap_map(1024 * 1024)) {
            __atomic_clear(&heap_lock, __ATOMIC_RELEASE);
            return 0;
        }
        heap_used = 0;
    }
    size = (size + 15) & ~(size_t)15;
    while (size > heap_size - heap_used) {
        size_t needed = size - (heap_size - heap_used);
        size_t grow = (needed + HEAP_GROWTH - 1) & ~(HEAP_GROWTH - 1);
        if (heap_size >= HEAP_LIMIT || grow > HEAP_LIMIT - heap_size) {
            __atomic_clear(&heap_lock, __ATOMIC_RELEASE);
            return 0;
        }
        if (!heap_map(grow)) {
            __atomic_clear(&heap_lock, __ATOMIC_RELEASE);
            return 0;
        }
    }
    void *result = heap_base + heap_used;
    heap_used += size;
    __atomic_clear(&heap_lock, __ATOMIC_RELEASE);
    return result;
}

void free(void *pointer) {
    (void)pointer;
}

static void append_char(char *buffer, size_t capacity, size_t *length, char value) {
    if (*length < capacity)
        buffer[(*length)++] = value;
}

static void append_unsigned(char *buffer, size_t capacity, size_t *length,
                            unsigned long value, unsigned long base, int width) {
    char digits[32];
    int count = 0;
    if (value == 0) {
        digits[count++] = '0';
    } else {
        while (value != 0) {
            unsigned long digit = value % base;
            digits[count++] = (char)(digit < 10 ? '0' + digit : 'a' + digit - 10);
            value /= base;
        }
    }
    while (count < width) {
        append_char(buffer, capacity, length, '0');
        width--;
    }
    while (count > 0)
        append_char(buffer, capacity, length, digits[--count]);
}

int printf(const char *format, ...) {
    char buffer[256];
    size_t length = 0;
    va_list arguments;
    __builtin_va_start(arguments, format);

    for (const char *cursor = format; *cursor; cursor++) {
        if (*cursor != '%') {
            append_char(buffer, sizeof(buffer), &length, *cursor);
            continue;
        }
        cursor++;
        if (*cursor == 's') {
            const char *text = __builtin_va_arg(arguments, const char *);
            while (*text)
                append_char(buffer, sizeof(buffer), &length, *text++);
        } else if (*cursor == 'c') {
            append_char(buffer, sizeof(buffer), &length, (char)__builtin_va_arg(arguments, int));
        } else if (*cursor == 'd') {
            int value = __builtin_va_arg(arguments, int);
            if (value < 0) {
                append_char(buffer, sizeof(buffer), &length, '-');
                value = -value;
            }
            append_unsigned(buffer, sizeof(buffer), &length, (unsigned int)value, 10, 1);
        } else if (*cursor == 'u') {
            unsigned int value = __builtin_va_arg(arguments, unsigned int);
            append_unsigned(buffer, sizeof(buffer), &length, value, 10, 1);
        } else if (*cursor == 'x') {
            unsigned long value = __builtin_va_arg(arguments, unsigned long);
            append_unsigned(buffer, sizeof(buffer), &length, value, 16, 1);
        } else if (*cursor == '%') {
            append_char(buffer, sizeof(buffer), &length, '%');
        } else {
            append_char(buffer, sizeof(buffer), &length, '%');
            if (*cursor)
                append_char(buffer, sizeof(buffer), &length, *cursor);
        }
    }
    __builtin_va_end(arguments);
    write(1, buffer, length);
    return (int)length;
}

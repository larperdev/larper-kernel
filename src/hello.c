extern void *mmap(unsigned long length);
extern void *malloc(unsigned long size);
extern int printf(const char *format, ...);
extern int open(const char *path, int flags);
extern long read(int fd, void *buffer, unsigned long length);
extern long write(int fd, const void *buffer, unsigned long length);
extern int close(int fd);

int main(void) {
    unsigned char *page = mmap(16384);
    if (!page) {
        printf("mmap failed\n");
        return 1;
    }
    printf("hello from C\n");
    printf("heap base %x\n", (unsigned long)page);
    for (unsigned long i = 0; i < 16384; i++) {
        if (page[i] != 0) {
            printf("heap was not zero at %d\n", (int)i);
            return 2;
        }
    }
    for (unsigned long i = 0; i < 16384; i++)
        page[i] = (unsigned char)(i * 37 + 11);
    for (unsigned long i = 0; i < 16384; i++) {
        if (page[i] != (unsigned char)(i * 37 + 11)) {
            printf("heap verify failed at %d\n", (int)i);
            return 3;
        }
    }
    char *a = malloc(64);
    char *b = malloc(128);
    if (!a || !b) {
        printf("malloc failed\n");
        return 4;
    }
    for (int i = 0; i < 64; i++)
        a[i] = (char)('A' + i % 26);
    a[63] = 0;
    printf("malloc %x %x %s\n", (unsigned long)a, (unsigned long)b, a);

    int fd = open("/etc/motd", 0);
    if (fd < 0) {
        printf("open /etc/motd failed\n");
        return 5;
    }
    char file_buffer[128];
    unsigned long total = 0;
    for (;;) {
        long count = read(fd, file_buffer, sizeof(file_buffer));
        if (count < 0) {
            printf("read failed\n");
            close(fd);
            return 6;
        }
        if (count == 0)
            break;
        write(1, file_buffer, (unsigned long)count);
        total += (unsigned long)count;
    }
    close(fd);
    printf("read %d bytes from /etc/motd\n", (int)total);
    if (open("/does/not/exist", 0) >= 0) {
        printf("invalid open unexpectedly succeeded\n");
        return 7;
    }
    printf("file descriptor test passed\n");
    return 0;
}

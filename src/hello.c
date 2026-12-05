extern void *mmap(unsigned long length);
extern void *malloc(unsigned long size);
extern int printf(const char *format, ...);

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
    return 0;
}

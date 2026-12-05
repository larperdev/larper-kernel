extern int printf(const char *format, ...);
extern unsigned long strlen(const char *text);
extern long channel_send(long channel, const void *buffer, unsigned long length);
extern long channel_recv(long channel, void *buffer, unsigned long capacity);
extern long service_lookup(const char *name);
extern void task_yield(void);

int main(void) {
    long channel = -1;
    for (int attempt = 0; attempt < 500; attempt++) {
        channel = service_lookup("echo");
        if (channel >= 0)
            break;
        task_yield();
    }
    if (channel < 0) {
        printf("ipc: echo service not found\n");
        return 1;
    }
    const char *ping = "ping from C";
    if (channel_send(channel, ping, strlen(ping)) < 0) {
        printf("ipc: send failed\n");
        return 2;
    }
    char reply[64];
    for (int attempt = 0; attempt < 1000; attempt++) {
        long length = channel_recv(channel, reply, sizeof(reply));
        if (length >= 0) {
            printf("ipc reply: %s\n", reply);
            return 0;
        }
        task_yield();
    }
    printf("ipc: timeout\n");
    return 3;
}

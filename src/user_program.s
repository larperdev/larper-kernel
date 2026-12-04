.section .rodata
.align 16
.global user_program_start
user_program_start:
    .code64
    /* sys_ticks(3) until it changes: proves the PIT IRQ preempts ring 3. */
    mov $3, %rax
    int $0x80
    mov %rax, %rbx
1:
    mov $3, %rax
    int $0x80
    cmp %rax, %rbx
    je 1b

    /* Read /etc/motd through the ramfs syscall, then print it. */
    subq $256, %rsp
    mov $4, %rax
    lea motd_path(%rip), %rdi
    mov $motd_path_end - motd_path, %rsi
    mov %rsp, %rdx
    mov $256, %rcx
    int $0x80
    cmpq $-1, %rax
    je 2f
    testq %rax, %rax
    jz 2f
    mov %rax, %rsi
    mov %rsp, %rdi
    mov $1, %rax
    int $0x80
2:
    addq $256, %rsp

    /* sys_write(1, message, length) */
    mov $1, %rax
    lea user_message(%rip), %rdi
    mov $user_message_end - user_message, %rsi
    int $0x80

    /* sys_exit(2, 0) */
    mov $2, %rax
    xor %rdi, %rdi
    int $0x80

1:
    jmp 1b

motd_path:
    .ascii "/etc/motd"
motd_path_end:

user_message:
    .ascii "init: hello from ring 3\n"
    .ascii "timer irq: delivered to ring 3\n"
    .ascii "syscalls: write, ticks, exit online\n"
user_message_end:

.global user_program_end
user_program_end:

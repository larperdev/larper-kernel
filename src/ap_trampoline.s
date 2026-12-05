.section .text
.balign 16
.global ap_trampoline_start
.global ap_trampoline_end
.type ap_trampoline_start, @function

.code16
ap_trampoline_start:
    cli
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x6FF8, %sp

    /* Fast A20 gate. */
    inb $0x92, %al
    orb $0x02, %al
    andb $0xFE, %al
    outb %al, $0x92

    lgdt 0x8000 + (ap_gdtr - ap_trampoline_start)

    movl %cr0, %eax
    orl $0x00000001, %eax
    movl %eax, %cr0

    .byte 0x66, 0xEA
    .long 0x8000 + (ap_pm32 - ap_trampoline_start)
    .word 0x08

.code32
ap_pm32:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs

    /* PAE, OSFXSR, OSXMMEXCPT. */
    movl %cr4, %eax
    orl $0x00000620, %eax
    movl %eax, %cr4

    movl 0x9000, %eax
    movl %eax, %cr3

    movl $0xC0000080, %ecx
    rdmsr
    orl $0x00000100, %eax
    wrmsr

    movl %cr0, %eax
    orl $0x80000001, %eax
    movl %eax, %cr0

    .byte 0xEA
    .long 0x8000 + (ap_long - ap_trampoline_start)
    .word 0x18

.code64
ap_long:
    movw $0x20, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs

    movabsq $0x9008, %rax
    movq (%rax), %rsp
    movabsq $0x9010, %rax
    movq (%rax), %rax
    jmp *%rax

.balign 8
ap_gdt:
    .quad 0x0000000000000000
    .quad 0x00CF9A000000FFFF  /* 32-bit code */
    .quad 0x00CF92000000FFFF  /* data */
    .quad 0x00AF9A000000FFFF  /* 64-bit code */
    .quad 0x00CF92000000FFFF  /* data */
ap_gdtr:
    .word (ap_gdtr - ap_gdt - 1)
    .long 0x8000 + (ap_gdt - ap_trampoline_start)

ap_trampoline_end:
.size ap_trampoline_start, ap_trampoline_end - ap_trampoline_start
.section .note.GNU-stack, "", @progbits

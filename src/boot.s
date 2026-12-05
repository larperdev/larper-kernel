/*
 * Multiboot2 entry stub: 32-bit protected mode -> x86_64 long mode.
 *
 * The image is an ELF64, so GRUB accepts it, but the Multiboot2 entry state is
 * still 32-bit protected mode with paging disabled.  This stub creates an
 * identity map of the first 4 GiB using 2 MiB pages (Rust extends this to
 * 64 GiB), enables PAE and long
 * mode, and jumps into Rust.
 */

.section .multiboot, "a"
.align 8
multiboot_header_start:
    .long 0xE85250D6                    /* Multiboot2 magic */
    .long 0                             /* architecture: i386 */
    .long multiboot_header_end - multiboot_header_start
    .long -(0xE85250D6 + 0 + (multiboot_header_end - multiboot_header_start))

    /* Information request: command line + memory map + framebuffer. */
    .align 8
    .short 1                            /* MULTIBOOT_HEADER_TAG_INFORMATION_REQUEST */
    .short 0
    .long 20
    .long 1                             /* command line tag */
    .long 6                             /* memory map tag */
    .long 8                             /* framebuffer tag */

    .align 8
    .short 0                            /* MULTIBOOT_HEADER_TAG_END */
    .short 0
    .long 8
multiboot_header_end:

.section .bss, "aw", @nobits
.align 4096
pml4:
    .skip 4096
pdpt:
    .skip 4096
pd0:
    .skip 4096
pd1:
    .skip 4096
pd2:
    .skip 4096
pd3:
    .skip 4096

.align 16
stack_bottom:
    .skip 65536
stack_top:

/* Values handed to us by GRUB, kept across the 32-bit to 64-bit transition. */
.align 8
boot_magic:
    .long 0
boot_info:
    .long 0

.section .text
.code32
.global _start
.type _start, @function
_start:
    cli
    cld
    mov $stack_top, %esp
    mov %eax, boot_magic
    mov %ebx, boot_info

    /* Clear the six page-table pages. */
    lea pml4, %edi
    xor %eax, %eax
    mov $((6 * 4096) / 4), %ecx
    rep stosl

    /* PML4[0] -> PDPT (paging entries are 8 bytes wide) */
    lea pml4, %edi
    lea pdpt, %eax
    or $0x3, %eax
    mov %eax, (%edi)
    movl $0, 4(%edi)

    /* PDPT[0..4] -> PD0..PD3 */
    lea pdpt, %edi
    lea pd0, %eax
    or $0x3, %eax
    mov $4, %ecx
1:
    mov %eax, (%edi)
    movl $0, 4(%edi)
    add $4096, %eax
    add $8, %edi
    loop 1b

    /* PD0..PD3: 2048 huge pages covering 0..4 GiB. */
    lea pd0, %edi
    mov $0x83, %eax                     /* present | writable | 2 MiB page */
    mov $(512 * 4), %ecx
1:
    mov %eax, (%edi)
    movl $0, 4(%edi)
    add $0x200000, %eax
    add $8, %edi
    loop 1b

    /* Enable PAE, OSFXSR and OSXMMEXCPT. */
    mov %cr4, %eax
    or $0x620, %eax                     /* CR4.PAE | OSFXSR | OSXMMEXCPT */
    mov %eax, %cr4

    mov $0xC0000080, %ecx               /* IA32_EFER */
    rdmsr
    or $0x100, %eax                     /* EFER.LME */
    wrmsr

    lea pml4, %eax
    mov %eax, %cr3

    lgdt gdt64_pointer
    mov %cr0, %eax
    and $0xFFFFFFF3, %eax               /* clear TS and EM */
    or $0x80000023, %eax                /* PG | PE | NE | MP */
    mov %eax, %cr0

    ljmp $0x08, $long_mode

.code64
long_mode:
    mov $0x10, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %ss
    mov %ax, %fs
    mov %ax, %gs

    movabs $stack_top, %rsp
    xor %ebp, %ebp
    movl boot_magic(%rip), %esi
    movl boot_info(%rip), %edi
    call kernel_main

1:
    cli
    hlt
    jmp 1b

.size _start, . - _start

.section .rodata
.align 8
gdt64:
    .quad 0x0000000000000000            /* null */
    .quad 0x00AF9A000000FFFF            /* ring-0 code, 64-bit */
    .quad 0x00CF92000000FFFF            /* ring-0 data */
gdt64_end:

.align 8
gdt64_pointer:
    .word gdt64_end - gdt64 - 1
    .long gdt64

.section .note.GNU-stack, "", @progbits

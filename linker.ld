/* Physical-memory layout for the kernel.
 *
 * GRUB loads this ELF64 image at 1 MiB.  The 32-bit entry trampoline builds
 * page tables that identity-map the first 4 GiB, switches to long mode, and
 * calls kernel_main.
 */
ENTRY(_start)
OUTPUT_FORMAT(elf64-x86-64)

KERNEL_BASE = 0x00100000;

SECTIONS
{
    . = KERNEL_BASE;
    _kernel_start = .;

    .multiboot : ALIGN(8)
    {
        KEEP(*(.multiboot))
    }

    .text : ALIGN(4096)
    {
        *(.text .text.*)
    }

    .rodata : ALIGN(4096)
    {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(4096)
    {
        *(.data .data.*)
    }

    .bss : ALIGN(4096)
    {
        _bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        _bss_end = .;
    }

    . = ALIGN(4096);
    _kernel_end = .;

    /DISCARD/ :
    {
        *(.eh_frame)
        *(.eh_frame_hdr)
        *(.comment)
        *(.note*)
        *(.rela*)
    }
}

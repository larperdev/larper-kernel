ENTRY(_start)
OUTPUT_FORMAT(elf64-x86-64)

SECTIONS
{
    . = 0xFFFF800000000000;
    _user_start = .;

    .text : ALIGN(4096)
    {
        *(.text .text.*)
        *(.ltext .ltext.*)
    }

    .rodata : ALIGN(4096)
    {
        *(.rodata .rodata.*)
        *(.lrodata .lrodata.*)
    }

    .data : ALIGN(4096)
    {
        *(.data .data.*)
        *(.ldata .ldata.*)
        *(.got .got.*)
    }

    .bss : ALIGN(4096)
    {
        *(.bss .bss.*)
        *(.lbss .lbss.*)
        *(COMMON)
    }

    . = ALIGN(4096);
    _user_end = .;

    /DISCARD/ :
    {
        *(.eh_frame)
        *(.eh_frame_hdr)
        *(.comment)
        *(.note*)
        *(.rela*)
    }
}

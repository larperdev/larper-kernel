# larper kernel

larper kernel is a small x86_64 operating system written from scratch in Rust.
It boots as an ELF64 Multiboot2 image, enters long mode through a hand-written
32-bit trampoline, sets up its own CPU tables and interrupt controller, launches
a ring-3 init program through an `int 0x80` syscall gate, and then runs an
interactive kernel shell on the UEFI linear framebuffer, COM1, and the legacy
VGA text buffer.

![larper kernel](docs/larpfetch.png)

There are no external crates: `no_std`, a custom linker script, custom boot
assembly, a bitmap physical-frame allocator, and a free-list kernel heap.

## Features

- GRUB Multiboot2 boot protocol
- 32-bit protected mode -> x86_64 long mode trampoline
- 4 GiB identity map using 2 MiB pages and a hand-built PML4/PDPT/PD
- On-demand 4 KiB paging in a dedicated higher-half window
- GDT with ring-0/ring-3 segments, a 64-bit TSS, and a double-fault IST stack
- IDT with all 32 CPU exceptions, remapped 8259 PIC IRQs, and a DPL-3 syscall gate
- Ring-3 init program, `int 0x80` write/ticks/exit/read-file syscalls, and return to kernel
- Timer interrupts delivered while the CPU is running ring-3 code
- PIT timer at 100 Hz, uptime tracking, PS/2 keyboard driver
- UEFI/GOP graphical desktop: wallpaper, top/bottom bars, framed terminal
- PS/2 mouse driver with a live cursor and button status
- Linear framebuffer text console with an embedded 8x16 font
- COM1 serial console and VGA text fallback
- CMOS real-time clock driver
- PCI configuration-space enumeration
- Polled ATA PIO disk driver with sector reads
- Multiboot2 memory-map parsing and boot command-line parsing
- Bitmap frame allocator (4 KiB frames, 4 GiB addressable)
- 1 MiB static heap with a coalescing free-list allocator
- `alloc` support (`Box`, `Vec`, `String`, `format!`)
- Volatile RAM filesystem visible to the shell and ring-3 init
- Shell command history, arrow-key recall, tab completion, Ctrl-L/Ctrl-U
- Interactive shell with memory, heap, CPU and timer diagnostics
- `larpfetch` compact badge art side-by-side with system information
- i8042 scan-code translation setup and a polling fallback for laptop keyboards
- Built-in automated self-test, run with `make test`

## Requirements

- Rust stable with the `x86_64-unknown-none` target
  (`rust-toolchain.toml` requests it automatically)
- `grub-mkstandalone` with the `x86_64-efi` GRUB modules
- `mtools` and `dosfstools` to create the FAT32 EFI image
- `parted` for `make usb-image`
- QEMU and OVMF to run it

Secure Boot must be disabled: the GRUB EFI binary is not signed.

On Arch Linux:

```sh
sudo pacman -S rustup grub mtools dosfstools qemu-system-x86 edk2-ovmf
rustup target add x86_64-unknown-none
```

If QEMU/OVMF or `mtools` are not installed locally, the helper scripts use the
Docker image named by `QEMU_IMAGE` / `TOOLS_IMAGE` (default `lnt-qemu:latest`).
That image must contain QEMU, OVMF, `mkfs.fat`, `mmd`, and `mcopy`.

## Build and run

```sh
make build    # kernel + build/esp.img (bootable UEFI FAT32 image)
make usb-image # kernel + build/larper-usb.img (512 MiB MBR/FAT32 USB image)
make run      # boot it interactively on the serial console
make test     # boot the self-test image and verify SELFTEST: PASS
```

The resulting `build/esp.img` can be booted directly, or
`build/larper-usb.img` can be written to a USB drive:

```sh
qemu-system-x86_64 \
  -machine pc -m 256M \
  -bios /usr/share/OVMF/OVMF.fd \
  -drive format=raw,file=build/esp.img,if=ide \
  -serial mon:stdio
```

For the full framebuffer path, replace `-display none` with a graphical
display or `-display vnc=127.0.0.1:1`; OVMF then supplies a GOP framebuffer.

The boot test uses the GRUB command line `selftest`:

```sh
qemu-system-x86_64 \
  -machine pc -m 256M -display none \
  -bios /usr/share/OVMF/OVMF.fd \
  -drive format=raw,file=build/esp-test.img,if=ide \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -no-reboot -serial file:build/serial-test.log
```

## Shell commands

| Command | Description |
| --- | --- |
| `help` | list commands |
| `echo <text>` | print text |
| `clear` | clear the framebuffer, VGA, and serial consoles |
| `version` | kernel version and build information |
| `uptime` | milliseconds and PIT ticks since boot |
| `date` | read the CMOS real-time clock |
| `larpfetch` | 50-column larper badge plus system information |
| `ls` | list ramfs files |
| `cat <path>` | print a ramfs file |
| `write <path> <text>` | create or overwrite a ramfs file |
| `rm <path>` | delete a ramfs file |
| `df` | show ramfs usage |
| `history` | show command history |
| `mem` | usable RAM, frame allocator, and paging information |
| `heap` | heap statistics and free-list consistency check |
| `pci`, `lspci` | enumerate PCI devices |
| `disks` | probe the legacy ATA channels |
| `hexdump [lba]` | dump one 512-byte disk sector |
| `vm` | show CR3 and the higher-half mapping window |
| `cpu` | CPUID vendor, family/model/stepping, and features |
| `ticks` | raw PIT tick counter |
| `test` | run all in-kernel self-tests |
| `ring3`, `user` | run the embedded ring-3 init program |
| `reboot` | reboot via the keyboard controller |
| `shutdown` | power off QEMU |
| `halt` | halt the CPU |

The console renders to the UEFI framebuffer when GRUB supplies one, with VGA
text and COM1 as fallbacks.

## How it boots

1. GRUB loads `kernel.elf` as a Multiboot2 ELF64 image at physical `0x100000`.
2. `src/boot.s` starts in 32-bit protected mode. It clears six page-table
   pages, identity-maps the first 4 GiB with 2 MiB pages, enables PAE and
   `EFER.LME`, enables paging, loads a temporary 64-bit GDT, and far-jumps to
   long mode.
3. The trampoline sets up the stack, passes the Multiboot2 information address
   and magic value in the SysV ABI registers, and calls `kernel_main`.
4. Rust initializes serial/framebuffer/VGA, the GDT/TSS, IDT, PIC, PIT, keyboard, frame
   allocator, and heap. It then enables interrupts.
5. GRUB's Multiboot2 framebuffer request selects a GOP mode. The kernel
   renders text with a built-in 8x16 font; VGA and COM1 remain fallbacks.
6. The embedded init binary is copied into user pages, the CPU switches to
   ring 3, and the init program uses `int 0x80` for write/ticks/exit and reads `/etc/motd` from ramfs. Timer
   interrupts are delivered through the TSS `rsp0` stack while it runs.
7. Init exits back to the kernel, which starts the interactive shell. The
   self-test path exits QEMU through `isa-debug-exit` instead.

## Layout

```
src/
  boot.s            Multiboot2 header, 32->64-bit trampoline, page tables
  main.rs           entry point, initialization order, panic handler
  shell.rs          interactive command loop
  larpfetch.rs      badge art + system summary
  larpfetch_art.txt 50-column larper badge ASCII art
  ui.rs             graphical chrome, wallpaper, status bars, mouse cursor
  selftest.rs       in-kernel runtime tests
  ramfs.rs          volatile RAM filesystem (shell + user syscall)
  syscall.rs        int 0x80 file/write/ticks/exit handlers
  user.rs           ring-3 init loader and kernel handoff
  user_program.s    embedded ring-3 init program
  user_entry.s      ring-3 iret entry and kernel resume path
  multiboot.rs      Multiboot2 tag and memory-map parser
  console.rs        framebuffer + serial + VGA console and print macros
  input.rs          keyboard/serial input multiplexer
  sync.rs           spin lock and static-buffer helper
  arch/
    gdt.rs          GDT, 64-bit TSS, double-fault IST
    idt.rs          IDT, exception dispatch, IRQ dispatch
    interrupts.s    exception/IRQ stubs and common iretq path
    interrupts.rs   interrupt enable/disable/halt helpers
    pic.rs          8259 PIC remap
    pit.rs          PIT timer
    rtc.rs          CMOS real-time clock
    mouse.rs        PS/2 auxiliary-port mouse
    keyboard.rs     PS/2 scan-code set 1 driver
    cpu.rs          CPUID, CR2/CR3, reboot/shutdown
  drivers/
    ata.rs          legacy ATA PIO disk driver
    framebuffer.rs  framebuffer, graphics primitives, 8x16 text, cursor
    pci.rs          PCI configuration-space enumeration
    serial.rs       16550 UART
    vga.rs          VGA text-mode writer
  font8x16.bin      embedded 8x16 console font
  memory/
    frames.rs       bitmap frame allocator
    heap.rs         coalescing free-list allocator and GlobalAlloc
    paging.rs       4 KiB higher-half page tables
boot/
  grub.cfg          normal GRUB menu entry
  grub-test.cfg     self-test GRUB menu entry
docs/
  larpfetch.png     framebuffer screenshot
scripts/
  build.sh          build kernel, GRUB EFI binary, FAT32 image
  build-usb.sh      build the 512 MiB MBR/FAT32 USB image
  run.sh            interactive QEMU boot
  test.sh           automated QEMU boot test
```

## Laptop compatibility

- The console uses the UEFI GOP framebuffer supplied by GRUB, so the internal
  laptop panel shows kernel and shell output instead of remaining on a stale
  VGA buffer.
- The i8042 driver enables controller scan-code translation, checks the
  output-buffer-full bit before reading, deduplicates held make codes, and
  polls as a fallback. This targets the Latitude E5450's internal AT keyboard
  and avoids duplicate characters.
- ATA probing is gated on the presence of a legacy PCI IDE function. On this
  laptop the SATA controller is AHCI/RAID (class 01:04), so `larpfetch` and
  `disks` do not poke undecoded legacy ports and cannot stall there.

## Design notes and limits

- The OS is single-CPU and currently runs one embedded ring-3 init process.
  There is no scheduler, process table, or interactive user shell yet. Normal
  interrupts use the current kernel stack; interrupts taken from ring 3 use the
  TSS `rsp0` privilege stack, and double faults use IST1.
- The first 4 GiB is identity-mapped with 2 MiB pages. Physical memory above
  4 GiB is ignored by both the frame allocator and the map.
- The 4 KiB paging API uses PML4 slot 256 (`0xFFFF_8000_0000_0000`) as a
  higher-half test window; it allocates page-table frames on demand.
- The ATA driver targets legacy IDE ports. The QEMU scripts use `-machine pc`
  so the boot disk appears as a PIIX IDE device; the laptop's AHCI/NVMe
  controller is not supported by this diagnostic driver.
- The heap is a fixed 1 MiB arena inside `.bss`. Frame allocator results are
  not used to grow it.
- ramfs is volatile: files live in the kernel heap and are lost on reboot. It
  is seeded with `/etc/motd`, `/etc/version`, and a user readme at boot.
- The console renders through the UEFI framebuffer when GRUB supplies a tag.
  The graphical shell reserves a framed terminal area, leaving room for the
  top bar, bottom status bar, wallpaper, and mouse cursor.
- VGA text and COM1 remain fallbacks when no framebuffer mode is available.
  The 8x16 font is embedded in the kernel.
- The PS/2 mouse is polled through IRQ12 into an atomic delta; the shell's idle
  loop applies it to the framebuffer cursor without taking locks in the IRQ.
- The keyboard driver programs the i8042 controller for set-1 translation and
  polls the controller as a fallback if firmware routes IRQ1 away from the
  8259. The built-in Dell Latitude E5450 keyboard is an i8042 device.
- The console uses polling for serial input and a lock-free ring buffer for
  keyboard input. It deliberately never allocates in panic or exception paths.
- `build/esp.img` is a partitionless FAT32 image with GRUB's EFI binary at
  `/EFI/BOOT/BOOTX64.EFI` and the kernel at `/boot/kernel.elf`. It boots with
  UEFI; a BIOS ISO is not included.
- The self-test checks the allocators, CPU tables, RTC, PCI bus, ATA disk,
  higher-half paging, ring-3 init, syscalls, timer interrupt delivery in ring 3,
  keyboard translation tables, allocation types, and a #BP exception round
  trip. A fatal page fault cannot be part of the automated run because it stops
  the machine; that path was checked manually.

## Verification

`make test` boots the kernel under GRUB + OVMF and checks for the
`SELFTEST: PASS` marker.  It exercises:

- CPUID leaves and the GDT/TSS/IDT tables
- the CMOS RTC, PCI enumeration, and an ATA PIO sector read
- the UEFI framebuffer tag and 8x16 text rendering (checked via VNC screendump)
- one keypress producing one character over the i8042 path
- graphical chrome and framebuffer capture at 800x600
- PS/2 mouse movement and button state
- `larpfetch` on an AHCI/q35 machine without touching legacy ATA ports
- the PIT interrupt path at 100 Hz
- 4 KiB higher-half mapping, translation, and TLB invalidation
- ring-3 entry, `int 0x80` syscalls, a timer interrupt in ring 3, and exit
- ramfs write/read/remove, the userland motd read, shell history, and completion
- heap alignment, contents, coalescing, accounting, and complete release
- physical frame allocation, writes, double-free rejection, and cleanup
- `Box`, `Vec`, `String`, and `format!` through the global allocator
- a breakpoint exception round trip through the IDT

The normal shell was also exercised interactively over serial and QEMU-injected
PS/2 keyboard input, including up-arrow history recall, tab completion, and the
ramfs commands; `panic` and a deliberate page fault were checked to ensure they
print diagnostics and halt without a triple fault.
`larpfetch` prints the 50-column badge art alongside live system details, so it
fits an 80-column terminal, including the laptop framebuffer console.

The framebuffer, keyboard translation/polling path, and USB image were verified
under QEMU/OVMF with a VNC display and injected i8042 key events. Physical
laptop boot still depends on the firmware boot menu and Secure Boot being off.

## License

MIT. See `LICENSE`.

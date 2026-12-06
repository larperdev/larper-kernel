# larper kernel

larper kernel is a small x86_64 operating system written from scratch in Rust.
It boots through GRUB/Multiboot2, enters long mode through a hand-written
trampoline, initializes the kernel, and then launches a **ring-3 userspace
desktop** with a Win9x-style shell.

![larper desktop](docs/desktop.png)

The kernel is `no_std` and uses no external crates.  The desktop is a separate
ELF binary compiled by `build.rs` and loaded into ring 3 by the kernel.

## Boot chain

```text
UEFI firmware -> GRUB -> larper kernel (ring 0) -> larper desktop (ring 3)
```

The kernel shell remains available as a fallback: use **Exit to kernel** in the
Start menu, type `exit`, or run `desktop` from the kernel shell to relaunch the
graphical environment.

## Features

- 32-bit protected-mode to x86_64 long-mode trampoline
- 64 GiB identity map with 2 MiB pages and a hand-built PML4/PDPT/PD
- GDT with ring-0/ring-3 segments, TSS, and a double-fault IST stack
- IDT with all CPU exceptions, PIC IRQs, and a DPL-3 `int 0x80` syscall gate
- Ring-3 userspace desktop ELF loader and higher-half user mappings
- Win9x-style desktop: teal background, desktop icons, beveled windows,
  blue title bars, menu bar, Start button, taskbar, and clock
- Start menu with **Larper terminal**, **About larper**, and **Exit to kernel**
- Floating About window: draggable, closable, and resizable from its lower-right
  grip; the Start menu is a second floating layer
- Userspace terminal with `help`, `echo`, `start`, `chess`, `level`, `save`,
  `engine`, `sfgo`, `sfmove`, `about`, `clear`, and `exit`
- Windowed chess app with original pixel-art pieces and board, click-to-move,
  castling, en passant, queen promotion, check/checkmate/stalemate detection,
  New/Level controls, Stockfish NNUE over IPC when the net module is present,
  and a native alpha-beta fallback otherwise
- Freestanding C runtime and a real per-process anonymous `mmap` heap; a C
  hello-world app runs in its own address space, verifies 16 KiB of heap,
  mallocs, prints through the kernel console, and exits with status 0
- C++ runtime with `operator new`/`delete`, throw stubs, and host libstdc++
  headers; `std::vector`, `std::sort`, `std::string`, and `std::optional` run
  inside the OS
- Per-process file descriptors: `open`, `read`, `write`, and `close` on top of
  the ramfs; the C demo reads `/etc/motd` through them
- Kernel message channels and a service registry: named services, fixed-size
  FIFO messages, ownership and close-on-exit; an isolated C client discovers
  the kernel `echo` service and exchanges messages with it
- btop-style system dashboard in the terminal: BSP CPU load with a 48-sample
  graph, online core count, AP task/switch/runtime counters, memory usage,
  heap/ramfs stats, scheduler counters, and a BSP task table
- `SYS_SYSINFO` and `SYS_TASKS` expose kernel memory, scheduler, and task data
  to userland; idle ticks make the CPU percentage meaningful
- Actual Stockfish 17 move-generation core vendored under GPLv3, with a
  `Position::set_start()` port; it runs in ring 3 and passes perft
- Stockfish 17 search core (`search`, `movepick`, `tt`, `timeman`, `score`)
  running in ring 3 through a ported NUMA/thread layer.  The `sfsearch`
  bench harness is deliberately single-threaded; the engine service uses the
  shared-address-space ThreadPool on the APs
- Real NNUE evaluation: the 132 MiB net is loaded as a Multiboot module,
  mapped read-only into the search process, and parsed into the in-process
  network (142 MiB) without copying the file
- FEN parser, legal-move application, and the standard 51-position Stockfish
  bench; depth 6 reproduces upstream exactly (59,450 nodes, all bestmoves)
- Persistent Stockfish engine service in its own ring-3 process, discovered
  over the IPC service registry; the desktop chess app plays against real
  Stockfish NNUE when the NNUE module is present and falls back to the native
  engine otherwise
- Multicore search: helper workers share the engine address space and run in
  ring 3 on the application processors, with park/unpark scheduling, a
  reschedule IPI for immediate wake, and shared TT/history/network; the
  service sizes itself from the online CPU count (up to the kernel's 64-CPU
  limit) and sizes the hash from the frames left free after the worker pool
  (64 MiB minimum, 512 MiB cap).  The user heap grows in 128 MiB chunks, so a
  64-thread pool's worker state
  is mapped only as it is allocated.  When
  idle it sleeps between requests instead of busy-polling, so the BSP load
  drops to 0%
- Per-move time budgets plus depth caps: chess levels 1-8 map to 50 ms-3 s
  search budgets, and the service accepts depth-only, time-only, or combined
  limits
- Durable FAT32 writes: a whole-file transaction is serialized, staged data
  and FAT links are flushed before the directory entry is committed, and the
  old chain is freed only afterwards.  AHCI uses FLUSH CACHE EXT and USB
  mass storage uses SCSI SYNCHRONIZE CACHE; FSInfo is advisory and updated
  last.  A failed flush is reported instead of claiming a durable save.
- Userland FAT32 persistence: `SYS_FAT_READ`/`SYS_FAT_WRITE` access the
  selected USB/AHCI volume; the desktop saves its chess level and window
  position to `/larper.cfg`, and the current game FEN to `/larper.game`
  immediately after every move.  A black-to-move save resumes the Stockfish
  search after reboot (falling back to the built-in engine if no service
  appears)
- Blinking text cursor in both the userspace terminal and kernel shell
- Incremental terminal typing: keypresses repaint only the input row, and
  full-screen clears use a fast zero-fill path
- The BSP routes the legacy ISA IRQs through the IOAPIC: PIT IRQ0 -> GSI2,
  keyboard IRQ1 -> GSI1, and mouse IRQ12 -> GSI12, all to the BSP LAPIC, then
  masks the 8259.  This is required on laptops such as the Dell E5450 whose
  firmware does not deliver those lines through the PIC.  The APs use their
  LAPIC timers.  `SYS_YIELD` watches the TSC age of the last tick and, if no
  timer has fired for 20 ms, spins with interrupts enabled instead of halting
  forever, so a silent timer cannot freeze the desktop input loop.  Keyboard
  and mouse input are also polled.
- PS/2 auxiliary-port mouse: controller output is drained before init, the
  device gets defaults/100 Hz/4 counts-per-mm/1:1 scaling and data reporting,
  and `SYS_MOUSE` also polls the 8042 when firmware routes IRQ12 somewhere the
  PIC never sees.  USB and I2C HID trackpads are not supported yet.
- Direct framebuffer syscall mapping; the desktop writes at native GOP resolution
- Preemptive round-robin scheduler for kernel threads and the ring-3 desktop,
  with per-task stacks, saved register state, FPU/FXSAVE state, and an idle task
- Per-task TSS.rsp0 kernel stacks, so timer interrupts taken in ring 3 can
  preempt the desktop and resume its user context with iretq
- Per-process PML4/CR3 address spaces sharing only the kernel identity map
- 100 Hz timer preemption plus `sleep`, `yield`, `spawn`, `kill`, and `ps`
- `uspawn` starts a background ring-3 worker in its own address space while the
  desktop is also running; the worker can be killed and its frames reaped
- `SYS_YIELD` cooperatively hands the CPU to kernel threads and halts when the
  run queue is empty, instead of spinning at 100% CPU
- 64 GiB bitmap frame allocator; no artificial 4 GiB RAM limit
- 1 MiB static kernel heap with a coalescing free-list allocator
- Volatile RAM filesystem used by the kernel shell and ring-3 init
- PCI enumeration, CMOS RTC, legacy ATA PIO diagnostics, CPUID, and serial/VGA
  fallback consoles
- Polled AHCI SATA and xHCI USB mass-storage drivers (BOT/SCSI) behind a block
  selector that prefers USB and falls back to AHCI
- FAT32 read/write on bare volumes and MBR partitions: LFN lookup, multi-cluster
  files, directories, delete, FAT mirror updates, and FSInfo maintenance
- `fattest` write/read/truncate self-test; QEMU persistence tests validated
  with `fsck.fat` on both 512-byte and 4 KiB clusters
- ACPI RSDP/RSDT/XSDT/MADT discovery, xAPIC setup, and an INIT-SIPI-SIPI
  trampoline that brings application processors online from a 16-bit entry
- Per-CPU GDT/TSS stacks, shared IDT, calibrated LAPIC timers, and a pinned
  preemptive kernel-thread scheduler on every application processor
- Ring-3 tasks on APs with per-CPU CR3/TSS switching and syscall routing;
  kernel high-half mappings are shared into every process address space
- Automated in-kernel self-test via `make test`

## Requirements

- Rust stable with the `x86_64-unknown-none` target
  (`rust-toolchain.toml` requests it automatically)
- `grub-mkstandalone` with the `x86_64-efi` GRUB modules
- `mtools` and `dosfstools` for the FAT32 image
- `parted` for `make usb-image`
- QEMU and OVMF to run it
- host `gcc`, `g++`, and `ld` for the freestanding C/C++ runtime demos

Secure Boot must be disabled: the GRUB EFI binary is not signed.

On Arch Linux:

```sh
sudo pacman -S rustup grub mtools dosfstools qemu-system-x86 edk2-ovmf parted
rustup target add x86_64-unknown-none
```

If QEMU/OVMF or `mtools` are not installed locally, the scripts use the Docker
image named by `QEMU_IMAGE` / `TOOLS_IMAGE` (default `lnt-qemu:latest`).  That
image must contain QEMU, OVMF, `mkfs.fat`, `mmd`, `mcopy`, and `parted`.

`make usb-image` omits the net.  `make usb-image-nnue` copies
`build/nnue.nnue` into the image as `/boot/nn-cffaa7088d7d.nnue` and boots the
GRUB module config.  Put a copy of the 132 MiB Stockfish net there (it is not
committed to the repository); without it the NNUE image still boots and the
chess app uses its built-in fallback engine.

## Build and run

```sh
make build           # kernel, userspace desktop, and build/esp.img
make usb-image       # 512 MiB MBR/FAT32 image: build/larper-usb.img
make usb-image-nnue  # same, with boot/grub-nnue.cfg and the NNUE net
IMAGE_SIZE_MB=8192 make usb-image-nnue  # size the FAT32 volume to the stick
make run             # interactive QEMU serial console
make test            # automated GRUB/OVMF self-test
make test-stockfish  # automated NNUE bench + multicore AP gate
```

### Write the USB stick

The image is a complete MBR/FAT32 UEFI disk and **erases the target device**.
Confirm the device name and exact byte size first.  The tested stick is a
`PDU15_8G` of 8,086,617,600 bytes (7.5 GiB), which is **smaller than 8 GiB**:

```sh
lsblk -b -d -o NAME,SIZE,MODEL
blockdev --getsize64 /dev/sdX
# For the 8,086,617,600-byte PDU15_8G, build a 7,600 MiB image:
IMAGE="$PWD/build/larper-usb-stick.img" IMAGE_SIZE_MB=7600 make usb-image-nnue
# Confirm the image is not larger than the device, then:
sudo dd if=build/larper-usb-stick.img of=/dev/sdX bs=4M conv=fsync status=progress
sync
```

The 7,600 MiB image was verified through emulated xHCI (15,564,800 sectors),
wrote `/larper.cfg`, and is fsck-clean apart from one reclaimable 4 KiB
cluster.  All allocated data ends within the first 176 MiB, so a
`count=128` (512 MiB) prefix write is sufficient; free clusters are zeroed on
allocation.  The physical `PDU15_8G` was written this way and then booted from
the stick itself: GRUB loaded the NNUE kernel, the module mapped, and the
engine reported `threads 4 hash 512 cpus 4 nnue 1`
([physical boot](docs/stick-boot.png)).  The final image includes AP reaping,
durable FAT saves, TSC timeouts, RAM-sized hash, and framebuffer log
isolation; it was rewritten after those changes and re-verified from the
physical stick.  Never point `dd` at a mounted device,
at a device smaller than the image, or at the host disk.

Framebuffer boot under QEMU:

```sh
qemu-system-x86_64 \
  -machine pc -m 2G \
  -display vnc=127.0.0.1:1 \
  -bios /usr/share/OVMF/OVMF.fd \
  -drive format=raw,file=build/esp.img,if=ide
```

The GRUB config asks for `1366x768x32` and falls back to `1024x768` and then
the firmware's preferred GOP mode.  The desktop uses the framebuffer's actual
width, height, pitch, and pixel format.

## Userspace desktop

The first screen is the userspace environment.  Type into the terminal:

| Command | Description |
| --- | --- |
| `help` | list desktop commands |
| `echo <text>` | append text to the terminal log |
| `start` | open the Start menu |
| `chess` | open the windowed chess app |
| `level [1-8]` | show or set the chess level (saved to USB storage) |
| `new` | reset the board and clear the engine's histories/TT |
| `save` | write the current chess position to `/larper.game` |
| `sfmove <uci>` | play a move and let Stockfish reply |
| `engine` | query the Stockfish service (threads, hash, CPUs, NNUE) |
| `sfgo` | run a start-position Stockfish probe search |
| `btop` | open the live system dashboard |
| `about` | open the floating About window |
| `clear` | clear the terminal log |
| `exit` | leave the desktop and return to the kernel shell |

The **Start** button opens a menu with terminal, Chess, Btop, About, and
Exit-to-kernel actions.  Click and drag the About title bar to move it, drag the
lower-right grip to resize it, and click its `X` to close it.

### Btop

![larper btop](docs/btop.png)

At 64 vCPUs the same dashboard reports `cores 64`, `AP tasks 63`, the engine
parked with the desktop running, and 988 MiB of 3063 MiB in use
([64-core btop](docs/btop64.png)).

Run `btop` in the terminal or choose **Start > Btop**.  The dashboard updates
twice a second and shows:

- CPU load and a 48-sample history graph
- memory usage with free/used frame counts
- kernel heap and ramfs usage
- task, switch, preemption, and user-exit counters
- a live task table with kind, state, runtime ticks, and switches

Press `q` or `Esc` to return to the terminal.  This is a terminal mode, not a
separate process yet; a windowed btop is a natural first client for the future
window server.

### Chess

![larper chess](docs/chess.png)

Open **Chess** from the desktop icon, the Start menu, or the terminal command
`chess`.  Click a piece, then a highlighted destination square.  **New**
resets the position; **Level** cycles through 1-8, which map to Stockfish
search budgets (50 ms up to 3 s, with a depth cap) when the engine service is
available.  `Esc` closes the window.
The pieces and board are original Larper assets.

On a 64-vCPU, 3 GiB guest the desktop reports `threads 64 hash 512 cpus 64
nnue 1`; `sfmove e2e4` plays the move and Stockfish replies `a7a6`
([engine screenshot](docs/engine64.png)).

When booted with the NNUE module (`boot/grub-nnue.cfg`, 132 MiB), the kernel
starts a persistent Stockfish service in its own ring-3 process.  The chess
window sends the current FEN over IPC and applies the returned best move, so
the player is facing real Stockfish NNUE.  If the service or module is absent,
the window falls back to the built-in alpha-beta engine.  `sfmove e2e4` in the
terminal exercises the same path without the mouse, and `sfgo` runs a
start-position probe.

## Kernel shell fallback

Exit the desktop to reach the kernel shell.  It retains the diagnostics.  A
`shell` Multiboot argument (for example `multiboot2 /boot/kernel.elf shell`)
skips the desktop at boot, which makes storage tests deterministic.

| Command | Description |
| --- | --- |
| `desktop` | launch the ring-3 desktop again |
| `help` | list kernel commands |
| `version`, `uptime`, `date` | kernel build/time info |
| `larpfetch` | 50-column badge and system summary |
| `ls`, `cat`, `write`, `rm`, `df` | volatile ramfs |
| `blockread <lba> <count>` | read up to 128 sectors and print the first bytes |
| `blockstress <lba> <count> <iterations> [delay]` | repeated block-read stress |
| `history`, `test`, `ring3` | shell/history/self-test/init |
| `hello` | run the demo C app and its mmap heap |
| `hellocpp` | run the demo C++ app (vector/sort/string/optional) |
| `echoserver` | start the kernel echo IPC service |
| `ipc` | run the C IPC client against the `echo` service |
| `stockfish` | run the Stockfish core perft demo |
| `ps` | list tasks, kind, state, runtime ticks, switches, and work |
| `spawn [name]` | start a preemptible kernel worker thread |
| `kill <id>` | stop a task created with `spawn` |
| `yield`, `sleep <ms>` | yield or block the current kernel thread |
| `sched`, `schedtest` | scheduler statistics and multitasking self-test |
| `uspawn` | start the background ring-3 worker process |
| `mem`, `heap`, `pci`, `disks`, `hexdump`, `vm`, `cpu` | diagnostics |
| `storage`, `ahci`, `usb` | selected block backend and controller probes |
| `fat`, `fatls`, `fatcat`, `fatstat` | FAT32 volume and file inspection |
| `fatwrite`, `fatmkdir`, `fatrm`, `fattest` | persistent writes and self-test |
| `mouse` | dump the last raw PS/2 mouse packets |
| `reboot`, `shutdown`, `halt` | power controls |

## Layout

```text
src/
  boot.s            Multiboot2 header and 32->64-bit trampoline
  main.rs           kernel entry and boot sequence
  desktop.rs        launcher for the userspace desktop
  desktop_user.rs   ring-3 desktop source (compiled by build.rs)
  process.rs        per-process ELF loader and address-space lifetime
  job.rs            background user-process job and address-space reaping
  user_worker.rs    background ring-3 worker source (compiled by build.rs)
  chess_ui.rs       original chess board, rules, perft, and level engine
  hello.rs          C demo launcher
  crt0.s            C startup and exit
  minic.c           minimal C runtime: syscalls, printf, malloc, mmap, fd I/O
  hello.c           C demo app
  hello_cpp.rs      C++ demo launcher
  minicpp.cpp       C++ runtime: new/delete and throw helpers
  cpp_compat.h      freestanding libstdc++ compatibility declarations
  hello_cpp.cpp     C++ demo app (vector/sort/string/optional)
  ipc.rs            kernel channels and service registry
  ipc_demo.rs       kernel echo service
  ipc_app.rs        C IPC client launcher
  ipc.c             C IPC client
  stockfish_perft.cpp  Stockfish core perft harness
  stockfish.rs      Stockfish perft launcher
  stockfish_search.cpp Stockfish NNUE bench harness
  stockfish_engine.cpp persistent engine service
  stockfish_search.rs  Search-core launcher
  sf_port.cpp       shared-address-space NUMA/thread/options/eval port
  sf_network_port.cpp  memory-backed NNUE loader and evaluator
third_party/stockfish/  vendored Stockfish source (GPLv3)
  userspace.ld      userspace linker script (loaded at 0xFFFF800000000000)
  ui.rs             kernel fallback Win9x chrome
  shell.rs          kernel shell, history, tab completion, text cursor
  sched.rs          preemptive kernel-thread and user-task scheduler
  switch.s          saved-register/FPU context switch
  larpfetch.rs      compact badge and system summary
  ramfs.rs          volatile RAM filesystem
  syscall.rs        int 0x80: exit/ticks/write/read-file/fb/key/mouse/yield
  user.rs           ring-3 entry/exit helpers
  user_program.s    minimal test/init user program
  user_entry.s      ring-3 iret entry and kernel resume path
  console.rs        framebuffer + serial + VGA console
  drivers/          block selection, AHCI, xHCI, FAT32, PS/2, PCI, RTC, video
  acpi.rs           RSDP/RSDT/XSDT/MADT discovery and CPU topology
  smp.rs            AP stacks, INIT-SIPI-SIPI startup, online/heartbeat state
  ap_trampoline.s   16-bit -> 32-bit -> 64-bit AP bootstrap copied to 0x8000
  memory/           frames, heap, paging, 64 GiB identity extension
  arch/             GDT/TSS, IDT, PIC, PIT, xAPIC, keyboard, mouse, CPU
boot/                normal and self-test GRUB configs
docs/                desktop screenshot
scripts/             build, USB image, run, test
```

## Design notes and limits

- The scheduler is still BSP-only.  Kernel threads are preemptively scheduled
  at 100 Hz with round-robin selection, per-task kernel stacks, and FXSAVE
  state.  A never-yielding worker is still preempted by the timer.
- APs run preemptive kernel and ring-3 tasks with per-CPU TSS/GDT, privilege
  stacks, LAPIC timers, CR3 switching, and round-robin scheduling.  AP user
  syscalls cover ticks, yield, exit, park/unpark, CPU count, and serial
  debug output; a fixed-delivery IPI wakes a parked worker as soon as the
  main thread posts work.  Thread creation maps a per-thread stack into an
  existing process address space and pins the helper to an AP; the Stockfish
  service uses this for multicore search.  mmap and file descriptors remain
  CPU-0-only.  Every loaded address space is registered with an immutable
  root, owned mappings, an owner refcount, and a thread refcount.  BSP and AP
  user threads attach and detach after switching off the root; the shell
  reaper frees one only when it is ownerless, threadless, and no CPU has the
  root loaded.  A per-CPU pending-exit record lets the idle context reap a
  finished task after it has switched off its kernel stack: thread-owned
  stacks are unmapped and returned to a 64-slot bitmap, borrowed process
  stacks stay with the process, and the task slot returns to Unused.  There
  is one slot per possible application processor (64), so the engine can size
  its pool from every online core and thread churn no longer exhausts slots.
- The desktop owns the framebuffer while it runs: kernel console output goes
  to the serial log instead of painting over the UI, and `SYS_KEY` stops
  consuming serial bytes so driver logs cannot become terminal input.
  Driver diagnostics are serial-only.
- Short in-memory spin locks defer task switches on the local CPU without
  masking interrupts; the AP task table and IPC use interrupt-safe locks.
  This prevents a timer from suspending a lock holder while another task spins
  with interrupts masked.  xHCI deadlines come from the calibrated TSC, so
  they still expire inside `int 0x80` syscalls when interrupts are masked.
- The syscall/scheduler ownership on CPU 0 is still the original single-CPU
  path.  A vector-65 reschedule IPI wakes parked AP workers; IOAPIC routing
  and unified cross-CPU process state are next.
- The ring-3 desktop is a scheduler task with its own kernel stack.  TSS.rsp0
  is switched with the task, so a 100 Hz timer interrupt in ring 3 can
  preempt the desktop, run a kernel thread or another user process, and
  resume the desktop's user context with iretq.  Its `SYS_YIELD` also hands
  the CPU to ready threads.
- Every user process has its own PML4.  The process PML4 copies only the
  kernel's identity-map entry, so kernel code, stacks, and physical-frame
  access remain available while the user window at `0xFFFF8000_0000_0000`
  is private to that process.  CR3 is switched with the task; user and kernel
  tasks therefore have isolated user mappings.
- The foreground desktop is waited on by `desktop::run`.  `uspawn` starts a
  second, independent user process from an embedded worker ELF and tracks it
  in `job.rs`; when its scheduler task exits, the next shell poll frees its
  data frames and page tables.  There is no userland `fork`/`exec`, IPC, or
  window server yet, and only one background job is tracked at a time.
- The built-in chess fallback is an original depth-limited alpha-beta search
  with material and piece-square evaluation.  It supports castling, en passant,
  and queen promotion; underpromotion, repetition draws, and the fifty-move
  rule are not implemented yet.  With the NNUE module, the window instead
  talks to the Stockfish service over IPC.
- User processes have an anonymous heap window at `0xFFFF_A000_0000_0000`.
  `SYS_MMAP` is a zeroing bump allocator; the whole window is reclaimed when
  the process address space is destroyed.  The demo C runtime uses it for its
  own heap and malloc arena.
- FAT32 creation supports long names for both files and directories: it
  writes a unique `NAME~N.EXT` short alias plus checksummed LFN directory
  entries, reads them back, and removes the LFN entries with the file.
- Each user task has a small file-descriptor table over the volatile ramfs.
  `open` is read-only today; `read` advances a per-fd offset; `write` targets
  stdout/stderr; `close` releases the slot.
- The Stockfish integration runs the real Stockfish 17 position, bitboard,
  attack, move-generation, search core, NNUE network, FEN parser, and a
  persistent request/reply service.  The search port uses a shared-address-
  space ThreadPool: the main worker searches on the BSP and helper workers
  run on the APs, sharing the TT, histories, and NNUE network.  Searches use
  a depth cap and/or a per-move time budget; UCI is not connected yet.
- The NNUE module must be passed by GRUB (`boot/grub-nnue.cfg`) and is mapped
  into the service process read-only.  Loading the net directly from FAT/USB
  was prototyped but is not shipped: the first xHCI metadata reads under large
  file mapping stall and enter a reset cascade even after 64 KiB batching, a
  longer timeout, and a warm-up read.  The module path is the supported one.
  The service channel carries requests;
  each client supplies a private reply channel so it cannot consume its own
  request.  `sfsearch` still runs the standard 51-position upstream bench at
  depth 6; it validates NNUE loading, FEN/move parsing, search, and move
  choice.  Time-budget search is implemented; UCI and finer strength tuning
  are next.
- The vendored engine reports version `dev` and targets net
  `nn-cffaa7088d7d`; it follows current upstream master rather than the older
  Stockfish 17 release nets.
- The btop dashboard asks the kernel for a `SysInfo` snapshot and up to 12
  task records.  `SYS_YIELD` counts time spent halted as idle, so the CPU
  percentage reflects actual work rather than time spent waiting for input.
- xHCI MMIO is mapped on demand for the current address space before every
  control, bulk, and probe operation.  This lets a user process enumerate and
  write USB storage, then lets the kernel shell read it back after the process
  exits, without a stale MMIO mapping fault.
- The C++ demo uses the host libstdc++ headers with an explicit `std::string`
  instantiation and `bits/basic_string.tcc`, plus our `operator new/delete`
  and throw stubs.  This proves the header-heavy STL path.  It is not a full
  libstdc++/libc++ port yet: iostreams, fstream, locale, threads, `chrono`,
  filesystem, and a full libc remain.
- IPC is a kernel service layer: 32 channels, 8 messages of 256 bytes each,
  and 16 named services.  A channel is owned by its creator and closed when
  that task exits; messages are copied across address spaces, never shared
  directly.  The echo service is a kernel thread; the client is a separate C
  process.  Blocking queues, shared-memory surfaces, userland `spawn`, and a
  window server are the next scalability layers.
- The first 64 GiB is identity-mapped with 2 MiB pages.  The frame allocator
  uses all RAM reported below that boundary; a 6 GiB QEMU guest reports and
  allocates the full 6 GiB.  The heap itself remains a fixed 1 MiB arena.
- The desktop maps the framebuffer directly into its address space.  Its layout
  uses the actual pixel dimensions; there is no CPU/GPU vsync, so the UI is
  event-driven and repaints immediately rather than synchronizing to a monitor
  refresh.
- Desktop text is software-rendered from an 8x16 bitmap font.  Typing and
  backspace only repaint the input row; Enter and multiline output redraw the
  terminal log glyph-by-glyph over a fast zero-filled client area.
- Serial output is automatically disabled if the UART fails its loopback test.
  This avoids per-character timeouts on machines without a COM1 device.
- The i8042 driver enables scan-code translation, checks OBF before reading,
  deduplicates held make codes, and polls as a fallback for IRQ1 routing.
  Polling only consumes keyboard bytes: the status register's AUX bit keeps
  mouse packets intact, and buttons are passed separately from motion.
- ATA probing is gated on a legacy PCI IDE function, so AHCI laptops do not
  touch undecoded ports.
- FAT32 is the persistent filesystem.  It supports bare FAT32 volumes and MBR
  partitions, 512-byte sectors, LFN lookup, multi-cluster read/write,
  directory create/remove, FAT mirror updates, and FSInfo maintenance.
  Plain 8.3 names use a single short directory entry; long names get a unique
  short alias plus checksummed LFN entries.  Creation and write timestamps
  come from the CMOS RTC, with 1980-01-01 as the invalid-clock fallback; GPT,
  exFAT, and journaling are not implemented.
- Storage prefers a USB xHCI mass-storage device, then AHCI.  xHCI currently
  handles directly attached bulk-only devices; hubs, EHCI, UAS, hotplug, and
  interrupt-driven I/O are not implemented.  A failed USB transfer triggers
  controller re-enumeration and one retry, with deadlines from the calibrated
  TSC so a lost completion cannot hang a syscall with interrupts masked.
  Bulk transfers time out in 3 s and control/command transfers in 1.5 s, so a
  failing boot-device read cannot hold the desktop for tens of seconds.
- NVMe is not supported.  The target laptop's SATA controller is in RAID mode,
  so the USB stick is the only persistent device on that machine.
- ramfs remains the volatile scratch filesystem used by the demos; the `fat*`
  command family uses the selected persistent block device.
- The Start button and About window are original Larper UI; no Windows logo is
  copied or embedded.
- The self-test covers CPU tables, allocators, ramfs, paging, RTC, PCI, ATA,
  framebuffer, keyboard, timer, preemptive kernel threads, ring-3 entry, and
  syscall round trips.  The scheduler test spawns three workers, blocks the
  shell for 60 ticks, verifies that all three made progress, and kills them.
  User-task preemption is exercised by the desktop itself; `sched` reports how
  many timer switches came from ring 3.  A fatal page fault is checked manually
  because it halts the machine.

## Portability roadmap

The portable-app path is native POSIX, not a Linux binary ABI:

1. C runtime and stable syscalls (done: mmap, fds, write, exit)
2. File descriptors and VFS (done: ramfs, stdout/stderr/stdin, FAT32 block
   backend; no unified VFS or mount table yet)
3. Service IPC and discovery (done: channels, registry, echo test)
4. Shared-memory surfaces, blocking queues, userland spawn-by-path
5. C++ runtime completion (full libc++/libstdc++, iostreams, threads, chrono,
   filesystem)
6. SDL2 framebuffer/input backend and a window server
7. Build SDK for recompiling C/C++ apps
8. Stockfish search/NNUE (done, including the persistent service and AP
   search threads); clock management, UCI, and deeper strength tuning remain

The target is source portability with native performance: apps are recompiled
against the Larper SDK, not run as unmodified Linux binaries.

## Verification

`make test` boots under GRUB + OVMF and requires `SELFTEST: PASS`.
`make test-stockfish` builds two 256 MiB NNUE images: one runs the standard
51-position depth-6 bench and requires exactly 59,450 nodes; the other starts
the engine service, runs a depth-12 search plus a 500 ms time-only search on
20 vCPUs, and requires the service to report all 20 threads with the AP
workers having switched.  The depth-search deadline scales with the online
CPU count so slow emulated hosts do not fail a healthy search.  The
userspace desktop has been verified under OVMF/VNC at 800x600 with:

- Win9x-style desktop, taskbar, Start menu, and floating About window
- Start menu opening from the Start button and terminal `start` command
- Floating About window move/resize/close behavior
- PS/2 mouse movement and button state
- 6 GiB guest boot with all RAM available to the frame allocator
- Framebuffer text at the actual GOP resolution and a userspace terminal
- Three kernel workers preempted round-robin while the shell stays responsive
- The ring-3 desktop timer-preempted alongside a background worker
- Desktop and background worker running concurrently in separate PML4s; the
  worker's runtime ticks increased from 47 to 610 while the desktop was open
- `kill <worker>` and a fresh `uspawn` reaping and recreating its address space
- Desktop relaunch after a sync `ring3` run, with the same worker still active
- `sleep 300` blocking the shell for 30 PIT ticks while workers keep running
- Chess perft: start 4 ply = 197281, Kiwipete 3 ply = 97862, en-passant
  position 4 ply = 43238
- Windowed chess: click-to-move, AI reply at levels 3/5/8, New/Level controls,
  drag and close
- C hello app: mmap base `ffffa00000000000`, 16 KiB zero/write/read verification,
  two mallocs, exit status 0; a second run reuses the same heap base after
  address-space cleanup
- File descriptors: `/etc/motd` read in 128-byte chunks through `open`/`read`/
  `close` (161 bytes), invalid path rejected
- C++ app: `std::vector` sort, `std::string` append, and `std::optional` all
  run in ring 3 and exit with status 0
- IPC: `ipc` before the server reports service-not-found; after `echoserver`
  it receives `ipc reply: ping from C`, exits 0, and `ps` shows the echo
  service blocked
- Stockfish core perft in ring 3:
  `perft 1 = 20`, `perft 2 = 400`, `perft 3 = 8902`, `perft 4 = 197281`
- Btop: 100% BSP CPU while a worker runs, 63% long-run average, five tasks
  (main, idle, worker, echo, desktop), heap 1023/1024 KiB, ramfs 3 files,
  and ring-3 preemption counters.  At idle the dashboard shows BSP 0%, the
  engine task `blocked`, `cores 4`, and `AP tasks 3`; a following `sfgo`
  still wakes it and returns a move
- One keypress producing one character; no legacy ATA probe on q35/AHCI
- SMP: QEMU `-smp 4` reports four MADT CPUs; APs 1-3 come online through
  INIT-SIPI-SIPI; `apspawn` starts workers on each AP; with two workers per
  AP, the per-CPU scheduler round-robins them (both works and switch counts
  advance) while LAPIC ticks continue
- SMP user mode: `apuspawn` loads the worker ELF into three independent
  address spaces; each runs in ring 3 on its AP, receives ticks, and exits
  with status 7 after its 1500-tick loop; LAPIC ticks keep advancing
- Stockfish NNUE bench: with the 132 MiB module, `sfsearch` loads the net and
  runs the standard 51-position depth-6 bench; total `59450` nodes and all 51
  bestmoves match upstream Stockfish built from the same source and net
- Persistent Stockfish service: the engine starts in its own ring-3 process,
  registers the `engine` service, and answers probe searches; desktop `sfgo`
  returns `e2e4` at 2518 nodes for the start position, and `sfmove e2e4`
  produces a real Stockfish reply (`e7e5`) in the chess window
- 64-vCPU USB session: a 64-vCPU, 3 GiB guest boots the desktop with the
  emulated xHCI stick, `engine` reports `threads 64 hash 512 cpus 64 nnue 1`,
  `level 3` writes `/larper.cfg`, and `sfmove e2e4` gets the Stockfish reply
  `a7a6` and saves `rnbqkbnr/1ppppppp/p7/8/4P3/8/PPPP1PPP/RNBQKBNR w KQkq
  - 0 2` to `/larper.game`; `fsck.fat` is clean.  A second boot of the same
  image reports `settings: loaded` and `game: resumed saved position`, restores
  Level 3, and shows the e4/a6 position
  ([resume screenshot](docs/resume64.png))
- Large guests: a 6 GiB QEMU guest reports 6137 MiB usable with 5997 MiB free
  in frames and completes a multicore depth-12 probe
- High CPU counts: `-smp 12` creates 11 `sfthread` workers and `-smp 16`
  creates 15; a depth-12 search on 16 vCPUs reports `e2e4` at 58,044 nodes
  with every worker accumulating ~15.6 s of runtime.  `-smp 20` creates 19
  helpers and reports `threads 20 of 20 online`, and `-smp 32` creates 31
  helpers, reports `threads 32 of 32 online`, and completes the depth-12 and
  time-only probes with 31 AP tasks.  `-smp 64 -m 3G` creates 63 helpers,
  reports `threads 64 of 64 online`, and completes both probes (`e2e4` at
  367,292 depth-12 nodes and 63 AP tasks).  The automated gate stays at 20
  vCPUs because TCG oversubscribes the four-core build host.
- SMP Stockfish: under QEMU `-smp 4`, three `sfthread` workers run in ring 3
  on APs 1-3.  A depth-12 start-position probe reports `e2e4` with about
  34k nodes and ~9 s of search time; each AP accumulates ~925 runtime ticks
  and parks afterwards.  Under `-smp 8`, seven `sfthread` workers run on APs
  1-7 and complete three repeated depth-12 probes with no faults; the
  reschedule IPI wakes every worker immediately.  The single-thread upstream
  bench still reproduces 59,450 nodes under `-smp 4`
- Time controls: `sfprobe 0 500` returns a move in ~590 ms and `sfprobe 0 50`
  returns in ~560 ms on TCG (depth 1 is the first time check); depth-only
  `sfprobe 8 0` returns in ~1 s, and a 200 ms level-3 `sfmove e2e4` produces
  the real reply `c7c5` in the chess window
- Engine info: desktop `engine` returns `threads 4 hash 512 cpus 4 nnue 1`
  under `-smp 4`, confirming the service sized the pool from the online CPUs
  and the table from free frames
- Durable FAT: an AHCI write of `durable` to `/persist.txt` was read back
  after a fresh boot, `fattest` passed with the new per-write flushes, and
  `fsck.fat` was clean.  The same write over xHCI persisted; heavy `fattest`
  still loses bulk-IN completions but now times out and recovers (including a
  logged flush failure) instead of hanging, and finishes with a clean fsck.
- FAT timestamps: a file created from the shell showed the current RTC date
  and time (`2026-12-06 12:37` in the guest) instead of 1980-01-01
- IOAPIC timer routing: desktop taskbar clock advanced to `00:15`, the
  cursor moved under monitor input, and the 20-vCPU engine gate still passed
  with the PIC masked
- Address-space lifetime: two desktop exit/relaunch cycles left free frames
  at 301,597 then 301,594 (three frames difference), proving the old root,
  heap, ELF, and stacks were reaped; the 20-vCPU engine gate still passed
- GUI isolation: with xHCI timeouts occurring during a desktop session, the
  framebuffer stayed clean and the terminal prompt remained usable; kernel
  logs appeared only in the serial log
- AP reaping: the shell `apexit` command ran 70 spawn/exit cycles twice with
  `70/70 spawned, 0 live AP task(s)` each time, and three `uworker` processes
  exited and disappeared from `apsched`; no faults
- New game: `new` resets the board, saves the start position, and asks the
  service to clear its histories and transposition table; a following
  `sfmove e2e4` still gets a Stockfish reply
- Persistence: with an emulated USB FAT32 volume, desktop `level 6` writes
  `/larper.cfg` with `level`, `chess_x`/`chess_y`, and
  `term_x`/`term_y`/`term_w`/`term_h`; kernel-shell `fatcat /larper.cfg` reads
  them and `storage` reports the USB backend.  After a reboot the desktop logs
  `settings: loaded`, restores the terminal at 20,30 500x300, and opens the
  chess window at its saved position and Level 6.  The xHCI MMIO remap fix
  keeps subsequent kernel USB access fault-free
- FAT long names: desktop `save` creates `/larper.game` with a
  `LARPER~1.GAM` short alias and LFN entry; host `mdir` shows the long name,
  kernel `fatcat /larper.game` reads the FEN, and `fsck.fat -n` reports no
  errors.  `fattest` also round-trips `/Long Test File.txt`, verifies a plain
  file after LFN deletion, creates/removes `/Long Directory Name/Inner
  File.txt`, and creates/removes twelve similar long names that force
  directory-cluster extension; FSInfo stays accurate
- Game persistence: `sfmove e2e4` saves the black-to-move FEN immediately;
  exiting while Stockfish thinks and rebooting resumes the search, writes
  `... c5 0 2`, and the chess window shows the e2e4/c7c5 position with White
  to move.  The saved FEN parser round-trips the fullmove counter correctly
- The single-CPU self-test still passes after the address-space sharing and
  per-CPU scheduler changes
- AHCI/FAT32: bare 64 MiB ESP and MBR 512 MiB image; `fattest` passes with
  512-byte and 4 KiB clusters; `fsck.fat` reports no errors
- Plain image fallback: `make usb-image` (no net/module) boots without the
  engine service; `engine` reports not running, the chess title stays
  "larper chess", and `sfmove e2e4` gets a native reply
- Soak: `sfmove e2e4`, `g1f3`, and `f1c4` each produce a Stockfish reply,
  save to `/larper.game`, and survive a reboot with the exact FEN
  `... w KQkq - 2 4`; no kernel faults.  The 8 GiB image resumed the saved
  `1.e4 e5` position, accepted `sfmove g1f3`, and persisted Stockfish's `d6`
  reply as `rnbqkbnr/ppp2ppp/3p4/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 3`
- USB-ready image: `make usb-image-nnue` produces an MBR/FAT32 disk
  containing GRUB, the kernel, and `/boot/nn-cffaa7088d7d.nnue`; 512 MiB,
  2 GiB, and 8 GiB images boot through emulated xHCI USB storage with the
  multicore engine, and the desktop level saved to `/larper.cfg` reloads
  after reboot.  The 8 GiB image reports 16,777,216 sectors, writes
  `/larper.cfg` and `/larper.game`, and `fsck.fat` is clean with 9 files and
  38,997/2,092,800 clusters in use.  The 7,600 MiB image sized for the
  8,086,617,600-byte `PDU15_8G` reports 15,564,800 sectors and writes
  `/larper.cfg` through xHCI
- USB diagnostics: `blockread 2200 128` and 100 back-to-back 4 KiB reads
  succeed through xHCI, which isolated the file-backed NNUE stall to first
  metadata access rather than transfer size.  The bulk timeout is 15 s, but
  mapping the 132 MiB net from FAT/USB remains unreliable; the GRUB module is
  the supported path.
- xHCI USB mass storage: QEMU `usb-storage` enumerates at high speed and
  SuperSpeed, INQUIRY/READ CAPACITY work, `fattest` passes, and
  `/boot/persist.txt` survived a reboot with a clean `fsck.fat`
- USB recovery: a timed-out transfer re-enumerates the controller and retries
  successfully

The USB-ready image is an MBR/FAT32 UEFI disk; `IMAGE_SIZE_MB` defaults to
512 MiB and can be sized to the target stick.  `make usb-image-nnue` includes
the 132 MiB NNUE net; 512 MiB, 2 GiB, and 8 GiB images have been booted as
emulated xHCI USB storage, the engine came up multicore, and `/larper.cfg` and
`/larper.game` persisted on the boot volume across a reboot.  An 8 GiB image
matching an 8 GiB device is built at `build/larper-usb-8g.img`; the
8,086,617,600-byte `PDU15_8G` uses the 7,600 MiB image at
`build/larper-usb-stick.img`.  The stick now boots that image and reports
`threads 4 hash 512`.

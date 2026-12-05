.section .text
.code64

.macro isr_no_error vector
    .global isr_\vector
    .type isr_\vector, @function
isr_\vector:
    pushq $0
    pushq $\vector
    jmp isr_common
.endm

.macro isr_error vector
    .global isr_\vector
    .type isr_\vector, @function
isr_\vector:
    pushq $\vector
    jmp isr_common
.endm

.macro irq vector
    .global irq_\vector
    .type irq_\vector, @function
irq_\vector:
    pushq $0
    pushq $\vector
    jmp isr_common
.endm

/* Exceptions without a CPU-pushed error code. */
isr_no_error 0
isr_no_error 1
isr_no_error 2
isr_no_error 3
isr_no_error 4
isr_no_error 5
isr_no_error 6
isr_no_error 7
isr_error    8
isr_no_error 9
isr_error    10
isr_error    11
isr_error    12
isr_error    13
isr_error    14
isr_no_error 15
isr_no_error 16
isr_error    17
isr_no_error 18
isr_no_error 19
isr_no_error 20
isr_error    21
isr_no_error 22
isr_no_error 23
isr_no_error 24
isr_no_error 25
isr_no_error 26
isr_no_error 27
isr_no_error 28
isr_error    29
isr_error    30
isr_no_error 31

irq 32
irq 33
irq 34
irq 35
irq 36
irq 37
irq 38
irq 39
irq 40
irq 41
irq 42
irq 43
irq 44
irq 45
irq 46
irq 47
irq 64
irq 65

.global isr_128
.type isr_128, @function
isr_128:
    pushq $0
    pushq $128
    jmp isr_common

isr_common:
    cld
    pushq %rax
    pushq %rcx
    pushq %rdx
    pushq %rbx
    pushq %rbp
    pushq %rsi
    pushq %rdi
    pushq %r8
    pushq %r9
    pushq %r10
    pushq %r11
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15

    movq %rsp, %rdi
    movq %rsp, %r12
    andq $-16, %rsp
    subq $512, %rsp
    fxsave64 (%rsp)
    call interrupt_dispatch
    fxrstor64 (%rsp)
    movq %r12, %rsp

    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %r11
    popq %r10
    popq %r9
    popq %r8
    popq %rdi
    popq %rsi
    popq %rbp
    popq %rbx
    popq %rdx
    popq %rcx
    popq %rax
    addq $16, %rsp
    iretq

.size isr_common, . - isr_common
.section .note.GNU-stack, "", @progbits

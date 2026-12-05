.section .text
.code64
.global _start
.type _start, @function
_start:
    xorq %rbp, %rbp
    andq $-16, %rsp
    call main
    movl %eax, %edi
    movq $2, %rax
    int $0x80
1:
    hlt
    jmp 1b
.size _start, . - _start

.section .note.GNU-stack, "", @progbits

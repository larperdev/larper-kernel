.section .text
.code64

/* void task_switch(u64 *old_rsp, u64 new_rsp, u8 *old_fx, const u8 *new_fx)
 *
 * Save the callee-saved registers and the FPU state of the running task, then
 * resume the next task from its saved stack.  The stack layout matches the
 * initial frame built by sched::prepare_stack:
 *
 *   [rsp]     r15
 *   [rsp + 8] r14
 *   [rsp + 16] r13
 *   [rsp + 24] r12
 *   [rsp + 32] rbp
 *   [rsp + 40] rbx
 *   [rsp + 48] return address
 *
 * The return address of a new task is its entry function; for an existing
 * task it is the instruction after its own task_switch call.
 */
.global task_switch
.type task_switch, @function
task_switch:
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15

    movq %rsp, (%rdi)
    fxsave64 (%rdx)

    movq %rsi, %rsp
    fxrstor64 (%rcx)

    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    ret
.size task_switch, . - task_switch

.section .note.GNU-stack, "", @progbits

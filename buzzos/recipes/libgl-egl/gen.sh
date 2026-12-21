#!/bin/bash
# gen.sh NOMBRES → ensamblador: cada función salta a la de verdad, que se busca la primera vez (los argumentos no se tocan)
i=0; echo '.text'
while read -r n; do
  printf '.globl %s\n.type %s,@function\n%s:\n endbr64\n movq tabla+%d(%%rip),%%r11\n testq %%r11,%%r11\n jz 1f\n jmp *%%r11\n1: pushq $%d\n jmp buscar\n.size %s,.-%s\n' $n $n $n $((i*8)) $i $n $n; i=$((i+1))
done < "$1"
cat <<'S'
.type buscar,@function
buscar:
 pushq %rbp
 movq %rsp,%rbp
 pushq %rax
 pushq %rdi
 pushq %rsi
 pushq %rdx
 pushq %rcx
 pushq %r8
 pushq %r9
 andq $-16,%rsp
 subq $128,%rsp
 movaps %xmm0,0(%rsp)
 movaps %xmm1,16(%rsp)
 movaps %xmm2,32(%rsp)
 movaps %xmm3,48(%rsp)
 movaps %xmm4,64(%rsp)
 movaps %xmm5,80(%rsp)
 movaps %xmm6,96(%rsp)
 movaps %xmm7,112(%rsp)
 movq 8(%rbp),%rdi
 call resolver
 movq %rax,%r11
 movaps 0(%rsp),%xmm0
 movaps 16(%rsp),%xmm1
 movaps 32(%rsp),%xmm2
 movaps 48(%rsp),%xmm3
 movaps 64(%rsp),%xmm4
 movaps 80(%rsp),%xmm5
 movaps 96(%rsp),%xmm6
 movaps 112(%rsp),%xmm7
 leaq -56(%rbp),%rsp
 popq %r9
 popq %r8
 popq %rcx
 popq %rdx
 popq %rsi
 popq %rdi
 popq %rax
 popq %rbp
 addq $8,%rsp
 jmp *%r11
S
printf '.local tabla\n.comm tabla,%d,16\n.section .rodata\nnombres:\n' $((i*8))
while read -r n; do echo " .asciz \"$n\""; done < "$1"
printf '.section .data.rel.ro,"aw"\n.hidden lista\n.globl lista\n.align 8\nlista:\n'; j=0; while read -r n; do echo " .quad nombres+$j"; j=$((j+${#n}+1)); done < "$1"
printf '.text\n.hidden poner\n.globl poner\nponer:\n leaq tabla(%%rip),%%rax\n movq %%rsi,(%%rax,%%rdi,8)\n ret\n.section .note.GNU-stack,"",@progbits\n'

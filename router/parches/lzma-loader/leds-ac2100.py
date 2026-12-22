# leds-ac2100.py DIR: el cargador lzma del Redmi AC2100 enseña con los LED en qué paso está (no hay pantalla):
#   ámbar fijo = el cargador corre · ámbar parpadeando rápido = el cargador falló · ámbar y blanco = salta al núcleo
import sys
p = sys.argv[1] + "/loader.c"; s = open(p).read()
leds = r'''
/* LED de sistema del Redmi AC2100: GPIO 6 ámbar y 8 blanco, activos a nivel bajo */
#define AC_REG(a) (*(volatile unsigned int *)(a))
static void ac_leds(int amber, int white)
{
	AC_REG(0xbe000060) = (AC_REG(0xbe000060) & ~(3 << 3)) | (1 << 3);	/* UART3 como GPIO */
	AC_REG(0xbe000600) |= (1 << 6) | (1 << 8);				/* salidas */
	AC_REG(amber ? 0xbe000640 : 0xbe000630) = 1 << 6;
	AC_REG(white ? 0xbe000640 : 0xbe000630) = 1 << 8;
}
'''
a = "static void halt(void)\n{"
assert s.count(a) == 1 and s.count("\tboard_init();\n") == 1 and s.count("\tkernel_entry = (void *) kernel_la;\n") == 1
s = s.replace(a, leds + a + "\n\tfor (;;) { volatile int i; ac_leds(1, 0); for (i = 0; i < 3000000; i++); ac_leds(0, 0); for (i = 0; i < 3000000; i++); }")
s = s.replace("\tboard_init();\n", "\tac_leds(1, 0);\n\tboard_init();\n")
s = s.replace("\tkernel_entry = (void *) kernel_la;\n", "\tac_leds(1, 1);\n\tkernel_entry = (void *) kernel_la;\n")
open(p, "w").write(s)

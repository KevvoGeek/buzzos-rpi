/* libGL y libOpenGL para un sistema sin X11: las funciones de OpenGL son las de Mesa, a las que se llega por EGL */
#include <stdio.h>
#include <stdlib.h>
extern void *eglGetProcAddress(const char *);
extern const char *const lista[] __attribute__((visibility("hidden")));
extern void poner(long, void *) __attribute__((visibility("hidden")));
static long nada(void) { return 0; }
__attribute__((visibility("hidden"), used)) void *resolver(long i) {
  void *p = eglGetProcAddress(lista[i]);
  if (!p) { if (getenv("LIBGL_DEBUG")) fprintf(stderr, "libgl-egl: %s no existe\n", lista[i]); p = (void *)nada; }
  poner(i, p); return p;
}

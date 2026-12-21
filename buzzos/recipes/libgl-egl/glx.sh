#!/bin/bash
# GLX es solo de X11: se contesta «no hay», y los programas pasan a EGL
echo 'extern void *eglGetProcAddress(const char *);'
echo 'void *glXGetProcAddress(const unsigned char *n){return eglGetProcAddress((const char*)n);}'
echo 'void *glXGetProcAddressARB(const unsigned char *n){return eglGetProcAddress((const char*)n);}'
grep -vE '^glXGetProcAddress(ARB)?$' "$1" | while read -r n; do echo "long $n(void){return 0;}"; done

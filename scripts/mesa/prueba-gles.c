// ¿carga el controlador para el chip simulado, crea contexto GLES y compila/enlaza/dibuja con sombreadores?
#include <stdio.h>
#include <errno.h>
#include <string.h>
#include <fcntl.h>
#include <gbm.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl31.h>
#define CK(x) if(!(x)){printf("FALLO %s egl=%x gl=%x\n",#x,eglGetError(),glGetError());return 1;}
int main(){int fd=open("/dev/dri/renderD128",O_RDWR);CK(fd>=0)struct gbm_device*g=gbm_create_device(fd);CK(g)
EGLDisplay d=eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR,g,0);CK(d)EGLint a,b,n;CK(eglInitialize(d,&a,&b))eglBindAPI(EGL_OPENGL_ES_API);
EGLint ca[]={EGL_SURFACE_TYPE,EGL_WINDOW_BIT,EGL_RENDERABLE_TYPE,EGL_OPENGL_ES3_BIT,EGL_RED_SIZE,8,EGL_NONE};EGLConfig c;CK(eglChooseConfig(d,ca,&c,1,&n)&&n)
EGLint xa[]={EGL_CONTEXT_MAJOR_VERSION,3,EGL_CONTEXT_MINOR_VERSION,1,EGL_NONE};EGLContext x=eglCreateContext(d,c,0,xa);CK(x)
CK(eglMakeCurrent(d,0,0,x))printf("RENDERER %s\nVERSION %s\nGBM %s\n",glGetString(GL_RENDERER),glGetString(GL_VERSION),gbm_device_get_backend_name(g));
struct gbm_bo*bo=gbm_bo_create(g,256,256,GBM_FORMAT_XRGB8888,GBM_BO_USE_RENDERING);if(!bo)printf("sin bo: %s\n",strerror(errno));
const char*vs="#version 310 es\nin vec2 p;out vec2 u;void main(){u=p;gl_Position=vec4(p,0,1);}",*fs="#version 310 es\nprecision highp float;in vec2 u;out vec4 o;uniform sampler2D t;void main(){o=texture(t,u)*u.x+vec4(sqrt(abs(u)),0,1);}";
GLuint v=glCreateShader(GL_VERTEX_SHADER),f=glCreateShader(GL_FRAGMENT_SHADER),p=glCreateProgram();GLint ok;
glShaderSource(v,1,&vs,0);glCompileShader(v);glShaderSource(f,1,&fs,0);glCompileShader(f);glAttachShader(p,v);glAttachShader(p,f);glLinkProgram(p);glGetProgramiv(p,GL_LINK_STATUS,&ok);CK(ok)
GLuint t,fb;glGenTextures(1,&t);glBindTexture(GL_TEXTURE_2D,t);glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,256,256);glGenFramebuffers(1,&fb);glBindFramebuffer(GL_FRAMEBUFFER,fb);glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,t,0);
CK(glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE)
float q[]={-1,-1,1,-1,0,1};glUseProgram(p);glEnableVertexAttribArray(0);glVertexAttribPointer(0,2,GL_FLOAT,0,0,q);glDrawArrays(GL_TRIANGLES,0,3);glFinish();CK(glGetError()==0)puts("DIBUJO_OK");return 0;}

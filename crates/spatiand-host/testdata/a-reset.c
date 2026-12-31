/* What a reset of the whole GPU is to one program, with nothing done to the GPU: from the A_RESET_AFTER-th piece of work
 * for its unit A_RESET_ON on (0 draws, 7 encodes) the kernel refuses every context that was there by then, and says that
 * it was reset. amdgpu alone. Loaded into the test by LD_PRELOAD (crates/spatiand-host/src/gpu.rs). */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>

/* drm/amdgpu_drm.h, as much of it as this needs. */
enum { CTX = 0x42, SUBMIT = 0x44, ALLOC = 1, QUERY = 4, RESET_AND_LOST = 3, WORK = 1 };
union ctx {
    struct { uint32_t op, flags, id; int32_t priority; } in;
    uint32_t id;
    uint64_t flags;
};
struct submit { uint32_t ctx, buffers, count, flags; uint64_t chunks; };
struct chunk { uint32_t kind, length; uint64_t data; };
struct work { uint32_t pad, flags; uint64_t at; uint32_t bytes, unit, instance, ring; };

static pthread_mutex_t held = PTHREAD_MUTEX_INITIALIZER;
static struct { int fd; uint32_t id; int lost; } known[1024];
static int count, done;

/* What it starts is spared. */
__attribute__((constructor)) static void alone(void) { unsetenv("LD_PRELOAD"); }

static int lost(int fd, uint32_t id) {
    for (int i = count - 1; i >= 0; i--)
        if (known[i].fd == fd && known[i].id == id) return known[i].lost;
    return 0;
}

int ioctl(int fd, unsigned long request, ...) {
    static int (*real)(int, unsigned long, void *);
    if (!real) real = dlsym(RTLD_NEXT, "ioctl");
    va_list more;
    va_start(more, request);
    void *said = va_arg(more, void *);
    va_end(more);
    int refused = 0, is = _IOC_TYPE(request) == 'd' ? _IOC_NR(request) : 0;
    if (is == SUBMIT) {
        struct submit *submit = said;
        uint64_t *chunks = (uint64_t *)(uintptr_t)submit->chunks;
        pthread_mutex_lock(&held);
        for (uint32_t i = 0; i < submit->count; i++) {
            struct chunk *chunk = (struct chunk *)(uintptr_t)chunks[i];
            if (chunk->kind != WORK) continue;
            struct work *work = (struct work *)(uintptr_t)chunk->data;
            if (work->unit == (uint32_t)atoi(getenv("A_RESET_ON")) && ++done == atoi(getenv("A_RESET_AFTER"))) {
                fprintf(stderr, "a reset, of %d contexts\n", count);
                for (int k = 0; k < count; k++) known[k].lost = 1;
            }
            refused = lost(fd, submit->ctx);
            break;
        }
        pthread_mutex_unlock(&held);
    }
    if (refused) {
        errno = ECANCELED;
        return -1;
    }
    union ctx was = is == CTX ? *(union ctx *)said : (union ctx){0};
    int r = real(fd, request, said);
    if (is == CTX && !r) {
        pthread_mutex_lock(&held);
        if (was.in.op == ALLOC && count < 1024) {
            known[count].fd = fd, known[count].id = ((union ctx *)said)->id, known[count++].lost = 0;
        } else if (was.in.op == QUERY && lost(fd, was.in.id)) {
            ((union ctx *)said)->flags |= RESET_AND_LOST;
        }
        pthread_mutex_unlock(&held);
    }
    return r;
}

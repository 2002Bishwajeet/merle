/* Counts the heap in use that graphics driver code asked for, which /proc can't tell from the app's
 * own. Preloaded into the app (scripts/ui/memory.sh), it leaves every block as glibc makes it and
 * keeps one bit for each 16 bytes of address space, set where a block of the driver's starts. The
 * file $RENDERER_HEAP names holds two 8-byte numbers, which scripts/rss.sh reads: the bytes in use
 * by the driver, then by everything. What the driver gets through a helper in libc (strdup, getline)
 * is only in the second. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <link.h>
#include <malloc.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);

#define ADDRESS_BITS 47
static _Atomic uint8_t *starts;
enum { RENDERER, ALL, COUNTS };
static _Atomic int64_t *in_use;

__attribute__((constructor)) static void start(void) {
    const char *path = getenv("RENDERER_HEAP");
    int file = path ? open(path, O_RDWR | O_CREAT | O_CLOEXEC, 0600) : -1;
    if (file < 0 || ftruncate(file, COUNTS * sizeof *in_use)) return;
    void *numbers = mmap(NULL, COUNTS * sizeof *in_use, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    close(file);
    size_t size = 1UL << (ADDRESS_BITS - 7);
    void *bits = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (numbers == MAP_FAILED || bits == MAP_FAILED) return;
    madvise(bits, size, MADV_NOHUGEPAGE);
    in_use = numbers;
    starts = bits;
}

/* Code in no file is what the driver compiled from shaders. libstdc++ is here because only the
 * driver is C++. */
static int is_renderer(void *caller) {
    static const char *const libraries[] = {"/libLLVM",   "/libgallium", "/libvulkan",   "/libEGL", "/libGL",
                                            "/libnvidia", "/libdrm",     "/libgbm",      "/libstdc++"};
    static _Thread_local struct { uintptr_t from, to; int renderer; } last[2];
    static _Thread_local unsigned next;
    uintptr_t at = (uintptr_t)caller;
    for (int i = 0; i < 2; i++)
        if (at >= last[i].from && at < last[i].to) return last[i].renderer;
    struct dl_find_object found;
    if (_dl_find_object(caller, &found)) return 1;
    int renderer = 0;
    for (size_t i = 0; i < sizeof libraries / sizeof *libraries; i++)
        renderer |= strstr(found.dlfo_link_map->l_name, libraries[i]) != NULL;
    next ^= 1;
    last[next].from = (uintptr_t)found.dlfo_map_start;
    last[next].to = (uintptr_t)found.dlfo_map_end;
    last[next].renderer = renderer;
    return renderer;
}

static void *made(void *block, void *caller) {
    uintptr_t at = (uintptr_t)block;
    if (!block || !starts || at >> ADDRESS_BITS) return block;
    int64_t size = (int64_t)malloc_usable_size(block);
    atomic_fetch_add(&in_use[ALL], size);
    if (is_renderer(caller)) {
        atomic_fetch_or(&starts[at >> 7], 1 << (at >> 4 & 7));
        atomic_fetch_add(&in_use[RENDERER], size);
    }
    return block;
}

static void gone(void *block) {
    uintptr_t at = (uintptr_t)block;
    if (!block || !starts || at >> ADDRESS_BITS) return;
    int64_t size = (int64_t)malloc_usable_size(block);
    uint8_t bit = 1 << (at >> 4 & 7);
    atomic_fetch_sub(&in_use[ALL], size);
    if (starts[at >> 7] & bit) {
        atomic_fetch_and(&starts[at >> 7], ~bit);
        atomic_fetch_sub(&in_use[RENDERER], size);
    }
}

#define CALLER __builtin_return_address(0)
void *malloc(size_t size) { return made(__libc_malloc(size), CALLER); }
void *calloc(size_t count, size_t size) { return made(__libc_calloc(count, size), CALLER); }
void *memalign(size_t align, size_t size) { return made(__libc_memalign(align, size), CALLER); }
void *aligned_alloc(size_t align, size_t size) { return made(__libc_memalign(align, size), CALLER); }
int posix_memalign(void **block, size_t align, size_t size) {
    if (align % sizeof(void *) || align & (align - 1) || !align) return EINVAL;
    void *new = __libc_memalign(align, size);
    if (!new) return ENOMEM;
    *block = made(new, CALLER);
    return 0;
}
/* Before the old block goes: another thread may be given its address at once. */
void *realloc(void *block, size_t size) {
    gone(block);
    return made(__libc_realloc(block, size), CALLER);
}
void free(void *block) {
    gone(block);
    __libc_free(block);
}

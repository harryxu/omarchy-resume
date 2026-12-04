#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>

/* Only redirect the kernel boot ID, so both sessions can use the real CLI
 * and the real snapshot files without editing their private metadata. */
static int open_with_boot_id(const char *symbol, const char *path, int flags, va_list args) {
    int (*original)(const char *, int, ...) = dlsym(RTLD_NEXT, symbol);
    const char *boot_id = getenv("OMARCHY_RESUME_TEST_BOOT_ID");
    if (boot_id && strcmp(path, "/proc/sys/kernel/random/boot_id") == 0)
        path = boot_id;
    if ((flags & O_CREAT) || (flags & O_TMPFILE) == O_TMPFILE)
        return original(path, flags, va_arg(args, mode_t));
    return original(path, flags);
}

#define REDIRECT_OPEN(symbol)                                       \
    int symbol(const char *path, int flags, ...) {                    \
        va_list args;                                                \
        va_start(args, flags);                                       \
        int fd = open_with_boot_id(#symbol, path, flags, args);        \
        va_end(args);                                                \
        return fd;                                                   \
    }

REDIRECT_OPEN(open)
REDIRECT_OPEN(open64)

/* A disk that fails, or whose machine does, as one program has it: none is made for it. What the program does to the files under A_DISK is
 * counted while A_DISK_ON is in its environment, and at the A_DISK_STEP-th thing it ends (77) before that is done; or, with an
 * A_DISK_ERROR (an errno), that and the A_DISK_STEPS - 1 things after it are not done, for that reason. Loaded into the tests by
 * LD_PRELOAD (crates/spatiand-sync/src/world.rs).
 *
 * A_DISK_KINDS: of these kinds alone: o a file made or opened to be written, w written, r renamed, u removed, d a folder made, s synced,
 * t given a time or a mode, l looked at.
 * A_DISK_HALF: what is to be written at that step is, by half.
 * A_DISK_POWER: the power goes, and with it what was written and not synced: such a file has its name and its time and nothing in it.
 * A_DISK_NAMES: and in this folder of it, and in those in there, the names that came or went since the folder that they are in was synced are as they were. */
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

/* The system's own of this name. */
#define REAL(name) ((__typeof__(&name))dlsym(RTLD_NEXT, #name))
enum { FILES = 4096, KEPT = 256 };

static char ours[FILES];
static int unsynced[KEPT], kept, count;
/* A name that was given (r), taken away (u) or made a folder's (d): and what had it before, if anything did, under another. */
static struct { char kind, from[PATH_MAX], to[PATH_MAX], was[PATH_MAX]; } names[KEPT];
static int named;

/* What it starts is spared. */
__attribute__((constructor)) static void alone(void) { unsetenv("LD_PRELOAD"); }

__attribute__((destructor)) static void said(void) { fprintf(stderr, "%d things done to the disk\n", count); }

static long number(const char *name, long otherwise) {
    const char *text = getenv(name);
    return text ? atol(text) : otherwise;
}

static int under(const char *path) {
    const char *disk = getenv("A_DISK");
    return disk && path && !strncmp(path, disk, strlen(disk));
}

static int is_ours(int fd) { return fd >= 0 && fd < FILES && ours[fd]; }

static int which(int fd) {
    struct stat its, other;
    if (fstat(fd, &its)) return -1;
    for (int i = 0; i < kept; i++)
        if (!fstat(unsynced[i], &other) && its.st_dev == other.st_dev && its.st_ino == other.st_ino) return i;
    return -1;
}

/* Whether its name is one of those that go with the power. */
static int goes(const char *path) {
    char folder[PATH_MAX];
    if (!getenv("A_DISK_ON") || !getenv("A_DISK_NAMES")) return 0;
    snprintf(folder, sizeof folder, "%s/%s", getenv("A_DISK"), getenv("A_DISK_NAMES"));
    return !strncmp(path, folder, strlen(folder));
}

static void name(char kind, const char *from, const char *to) {
    if ((!goes(from) && !goes(to)) || named == KEPT) return;
    names[named].kind = kind;
    strcpy(names[named].from, from);
    strcpy(names[named].to, to);
    snprintf(names[named].was, PATH_MAX, "%s-was-%d", getenv("A_DISK"), named);
    if (kind != 'd' && REAL(link)(to, names[named].was)) names[named].was[0] = 0;
    named++;
}

/* As it was not done after all. */
static int undone(int done, int before) {
    if (done) named = before;
    return done;
}

static int is_in(const char *path, const char *folder) {
    size_t length = strlen(folder);
    return goes(path) && !strncmp(path, folder, length) && path[length] == '/' && !strchr(path + length + 1, '/');
}

/* The names in this folder are on the disk. */
static void synced(int fd) {
    char link[64], folder[PATH_MAX];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t length = readlink(link, folder, sizeof folder - 1);
    if (length < 0) return;
    folder[length] = 0;
    int left = 0;
    for (int i = 0; i < named; i++)
        if (!is_in(names[i].from, folder) && !is_in(names[i].to, folder)) names[left++] = names[i];
    named = left;
}

static void ends(void) {
    while (named-- > 0) {
        if (names[named].kind == 'd') REAL(rename)(names[named].to, names[named].was);
        if (names[named].kind == 'r') REAL(rename)(names[named].to, names[named].from);
        if (names[named].kind != 'd' && names[named].was[0]) REAL(rename)(names[named].was, names[named].to);
    }
    for (int i = 0; i < kept && getenv("A_DISK_POWER"); i++) {
        struct stat was;
        fstat(unsynced[i], &was);
        struct timespec times[2] = {was.st_atim, was.st_mtim};
        REAL(ftruncate64)(unsynced[i], 0);
        REAL(futimens)(unsynced[i], times);
    }
    _exit(77);
}

/* Whether this is not to be done to `path`; `half`, if something of it can be first. */
static int fails(char kind, const char *path, int *half) {
    const char *kinds = getenv("A_DISK_KINDS");
    if (!getenv("A_DISK_ON") || (kinds && !strchr(kinds, kind))) return 0;
    long at = number("A_DISK_STEP", 0), n = ++count, error = number("A_DISK_ERROR", 0);
    if (!at || n < at || n >= at + number("A_DISK_STEPS", 1)) return 0;
    if (half && n == at && getenv("A_DISK_HALF")) {
        *half = 1;
        return 0;
    }
    if (!error) ends();
    fprintf(stderr, "%ld: %c %s fails\n", n, kind, path);
    errno = error;
    return 1;
}

static int to_be_written(int flags) { return (flags & (O_WRONLY | O_RDWR | O_CREAT | O_TRUNC)) != 0; }

int open64(const char *path, int flags, ...) {
    va_list more;
    va_start(more, flags);
    int mode = flags & (O_CREAT | O_TMPFILE) ? va_arg(more, int) : 0;
    va_end(more);
    if (under(path) && fails(to_be_written(flags) ? 'o' : 'l', path, NULL)) return -1;
    int fd = REAL(open64)(path, flags, mode);
    if (fd >= 0 && fd < FILES) ours[fd] = under(path);
    return fd;
}

int close(int fd) {
    if (fd >= 0 && fd < FILES) ours[fd] = 0;
    return REAL(close)(fd);
}

/* So many bytes were written to it. */
static ssize_t wrote(int fd, ssize_t bytes, int half) {
    if (bytes > 0 && kept < KEPT && which(fd) < 0) unsynced[kept++] = dup(fd);
    if (half && !number("A_DISK_ERROR", 0)) ends();
    return bytes;
}

ssize_t write(int fd, const void *bytes, size_t length) {
    int half = 0;
    if (!is_ours(fd)) return REAL(write)(fd, bytes, length);
    if (fails('w', "", &half)) return -1;
    return wrote(fd, REAL(write)(fd, bytes, half ? length / 2 : length), half);
}

ssize_t copy_file_range(int from, off64_t *at, int to, off64_t *there, size_t length, unsigned int flags) {
    int half = 0;
    if (!is_ours(to)) return REAL(copy_file_range)(from, at, to, there, length, flags);
    if (fails('w', "", &half)) return -1;
    struct stat64 whole;
    if (half && !fstat64(from, &whole) && (off64_t)length > whole.st_size) length = whole.st_size;
    return wrote(to, REAL(copy_file_range)(from, at, to, there, half ? length / 2 : length, flags), half);
}

ssize_t sendfile64(int to, int from, off64_t *at, size_t length) {
    int half = 0;
    if (!is_ours(to)) return REAL(sendfile64)(to, from, at, length);
    if (fails('w', "", &half)) return -1;
    return wrote(to, REAL(sendfile64)(to, from, at, half ? length / 2 : length), half);
}

int ftruncate64(int fd, off64_t length) { return is_ours(fd) && fails('w', "", NULL) ? -1 : REAL(ftruncate64)(fd, length); }

int fsync(int fd) {
    if (!is_ours(fd)) return REAL(fsync)(fd);
    if (fails('s', "", NULL)) return -1;
    int done = REAL(fsync)(fd), i = which(fd);
    if (!done) synced(fd);
    if (!done && i >= 0) {
        REAL(close)(unsynced[i]);
        unsynced[i] = unsynced[--kept];
    }
    return done;
}

int futimens(int fd, const struct timespec times[2]) { return is_ours(fd) && fails('t', "", NULL) ? -1 : REAL(futimens)(fd, times); }

int fchmod(int fd, mode_t mode) { return is_ours(fd) && fails('t', "", NULL) ? -1 : REAL(fchmod)(fd, mode); }

int chmod(const char *path, mode_t mode) { return under(path) && fails('t', path, NULL) ? -1 : REAL(chmod)(path, mode); }

int rename(const char *from, const char *to) {
    int before = named;
    if ((under(from) || under(to)) && fails('r', to, NULL)) return -1;
    name('r', from, to);
    return undone(REAL(rename)(from, to), before);
}

int unlink(const char *path) {
    int before = named;
    if (under(path) && fails('u', path, NULL)) return -1;
    name('u', path, path);
    return undone(REAL(unlink)(path), before);
}

int rmdir(const char *path) { return under(path) && fails('u', path, NULL) ? -1 : REAL(rmdir)(path); }

int mkdir(const char *path, mode_t mode) {
    int before = named;
    if (under(path) && fails('d', path, NULL)) return -1;
    name('d', path, path);
    return undone(REAL(mkdir)(path, mode), before);
}

DIR *opendir(const char *path) { return under(path) && fails('l', path, NULL) ? NULL : REAL(opendir)(path); }

ssize_t read(int fd, void *bytes, size_t length) { return is_ours(fd) && fails('l', "(read)", NULL) ? -1 : REAL(read)(fd, bytes, length); }

int statx(int folder, const char *path, int flags, unsigned int mask, struct statx *its) {
    return (path && *path ? under(path) : is_ours(folder)) && fails('l', path, NULL) ? -1 : REAL(statx)(folder, path, flags, mask, its);
}

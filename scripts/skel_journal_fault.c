// Test-only write faults for verify_skel_recovery.py. Stop inside the append
// so a fast machine cannot start the next tool or request before a poller runs.
#define _GNU_SOURCE
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifdef __APPLE__
#define real_write write
#else
#include <sys/syscall.h>
static ssize_t real_write(int fd, const void *buf, size_t len) {
    return syscall(SYS_write, fd, buf, len);
}
#endif

#define contains(s) (memmem(buf, len, s, sizeof(s) - 1) != NULL)

static ssize_t fixture_write(int fd, const void *buf, size_t len) {
    const char prefix[] = "{\"timestamp\":";
    if (len < sizeof(prefix) || memcmp(buf, prefix, sizeof(prefix) - 1))
        return real_write(fd, buf, len);

    const char *fault = getenv("SKEL_JOURNAL_FAULT");
    if (!fault)
        return real_write(fd, buf, len);
    if (!strcmp(fault, "crash-compaction") && contains("\"type\":\"compacted\"")) {
        if (real_write(fd, buf, len / 2) == (ssize_t)(len / 2))
            _exit(86);
        _exit(87);
    }
    if (contains("\"type\":\"response_item\"") && contains("\"tool_journal\":")) {
        int result = contains("\"outcome\":true");
        int first = contains("\"index\":0");
        int second = contains("\"index\":1");
        if ((!strcmp(fault, "fail-intent") && !result && second) ||
            (!strcmp(fault, "fail-result") && result && first) ||
            (!strcmp(fault, "fail-last") && result && second)) {
            errno = EIO;
            return -1;
        }
        // The first call is done, and nothing of its result reaches the file.
        if (!strcmp(fault, "crash-before") && result && first)
            _exit(86);
        // The result of an accepted checkpoint is durable. Its view is not installed.
        int accepted = !strcmp(fault, "checkpoint-crash") && contains("checkpoint accepted");
        if (result && (accepted || (!strcmp(fault, "crash-between") && first) ||
                       (!strcmp(fault, "crash-complete") && second))) {
            if (real_write(fd, buf, len) == (ssize_t)len)
                _exit(86);
            _exit(87);
        }
    }
    return real_write(fd, buf, len);
}

#ifdef __APPLE__
__attribute__((used, section("__DATA,__interpose")))
static const struct { void *replacement, *original; } hook = {fixture_write, write};

// For Skel alone. System Integrity Protection keeps this from the programs of macOS. Where it is off,
// as on GitHub's Macs, they would get it as well, and a library that is not for their kind of
// processor, arm64e, ends them: first of all the sandbox that commands run in.
__attribute__((constructor)) static void not_for_children(void) {
    unsetenv("DYLD_INSERT_LIBRARIES");
}
#else
ssize_t write(int fd, const void *buf, size_t len) {
    return fixture_write(fd, buf, len);
}
#endif

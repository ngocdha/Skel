// Test-only log of every connect() call, for verify_skel_startup.py. Each call
// appends one line to the file named by SKEL_CONNECT_LOG before it proceeds, so
// a connection that goes around the proxy is seen even if it fails.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#ifdef __APPLE__
#define real_connect connect
#else
#include <sys/syscall.h>
static int real_connect(int fd, const struct sockaddr *address, socklen_t length) {
    return syscall(SYS_connect, fd, address, length);
}
#endif

static int fixture_connect(int fd, const struct sockaddr *address, socklen_t length) {
    const char *path = getenv("SKEL_CONNECT_LOG");
    char line[256] = "other\n", host[INET6_ADDRSTRLEN] = "";
    if (path && address) {
        if (address->sa_family == AF_INET) {
            const struct sockaddr_in *in = (const void *)address;
            inet_ntop(AF_INET, &in->sin_addr, host, sizeof(host));
            snprintf(line, sizeof(line), "inet %s %d\n", host, ntohs(in->sin_port));
        } else if (address->sa_family == AF_INET6) {
            const struct sockaddr_in6 *in = (const void *)address;
            inet_ntop(AF_INET6, &in->sin6_addr, host, sizeof(host));
            snprintf(line, sizeof(line), "inet6 %s %d\n", host, ntohs(in->sin6_port));
        } else if (address->sa_family == AF_UNIX) {
            const struct sockaddr_un *un = (const void *)address;
            // An abstract name starts with a zero byte.
            snprintf(line, sizeof(line), "unix %s\n", un->sun_path[0] ? un->sun_path : un->sun_path + 1);
        }
        int log = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (log >= 0) {
            // One short append, so lines from several threads do not mix.
            if (write(log, line, strlen(line)) < 0) {
            }
            close(log);
        }
    }
    return real_connect(fd, address, length);
}

#ifdef __APPLE__
__attribute__((used, section("__DATA,__interpose")))
static const struct { void *replacement, *original; } hook = {fixture_connect, connect};

// For Skel alone. System Integrity Protection keeps this from the programs of macOS. Where it is off,
// as on GitHub's Macs, they would get it as well, and a library that is not for their kind of
// processor, arm64e, ends them: first of all the sandbox that commands run in.
__attribute__((constructor)) static void not_for_children(void) {
    unsetenv("DYLD_INSERT_LIBRARIES");
}
#else
int connect(int fd, const struct sockaddr *address, socklen_t length) {
    return fixture_connect(fd, address, length);
}
#endif

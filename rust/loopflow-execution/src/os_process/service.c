#include <dlfcn.h>
#include <spawn.h>
#include <unistd.h>

// A server or holder can outlive its launcher. Start it responsible for
// itself so TCC sees the same app before and after the launcher exits.
int lf_spawn_service(pid_t *pid, char *const argv[], char *const envp[],
                     const char *cwd, const int stdio[3]) {
    int (*disclaim)(posix_spawnattr_t *, int) =
        dlsym(RTLD_DEFAULT, "responsibility_spawnattrs_setdisclaim");
    if (!disclaim) {
        *pid = 0; // Ask the caller to use its ordinary detached spawn.
        return 0;
    }

    posix_spawnattr_t attr;
    int error = posix_spawnattr_init(&attr);
    if (error) return error;

    posix_spawn_file_actions_t actions;
    error = posix_spawn_file_actions_init(&actions);
    if (error) {
        posix_spawnattr_destroy(&attr);
        return error;
    }

    error = posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSID | POSIX_SPAWN_CLOEXEC_DEFAULT);
    if (!error) error = disclaim(&attr, 1);
    if (!error && cwd) {
#if __MAC_OS_X_VERSION_MIN_REQUIRED >= 260000
        error = posix_spawn_file_actions_addchdir(&actions, cwd);
#else
        error = posix_spawn_file_actions_addchdir_np(&actions, cwd);
#endif
    }
    for (int fd = 0; !error && fd <= STDERR_FILENO; ++fd) {
        error = stdio[fd] == fd
            ? posix_spawn_file_actions_addinherit_np(&actions, fd)
            : posix_spawn_file_actions_adddup2(&actions, stdio[fd], fd);
    }
    if (!error) error = posix_spawn(pid, argv[0], &actions, &attr, argv, envp);

    posix_spawn_file_actions_destroy(&actions);
    posix_spawnattr_destroy(&attr);
    return error;
}

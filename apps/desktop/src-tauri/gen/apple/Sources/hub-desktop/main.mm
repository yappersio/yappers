#include "bindings/bindings.h"
#include <sys/resource.h>

extern "C" {
void hub_ios_native_install(void *view, const char *cache_root);
void hub_ios_native_open_url(const char *url);
bool hub_ios_exclude_from_backup(const char *path);
void hub_ios_register_native_hooks(
    void (*install)(void *, const char *),
    void (*open_url)(const char *),
    bool (*exclude_from_backup)(const char *));
}

int main(int argc, char * argv[]) {
#if DEBUG
	// Tauri's development protocol fetches Vite modules over separate HTTP connections.
	// Keep that initial module burst within the system's permitted descriptor limit.
	struct rlimit files;
	if (getrlimit(RLIMIT_NOFILE, &files) == 0 && files.rlim_cur < 2048) {
		files.rlim_cur = files.rlim_max < 2048 ? files.rlim_max : 2048;
		setrlimit(RLIMIT_NOFILE, &files);
	}
#endif
	hub_ios_register_native_hooks(
	    hub_ios_native_install,
	    hub_ios_native_open_url,
	    hub_ios_exclude_from_backup);
	ffi::start_app();
	return 0;
}

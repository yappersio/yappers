#include "bindings/bindings.h"
#include <sys/resource.h>

extern "C" {
void hub_ios_native_install(void *view, const char *cache_root);
void hub_ios_native_open_url(const char *url);
void hub_ios_push_boot(void);
void hub_ios_push_request(int32_t action, uint64_t id);
void hub_ios_push_deliver(uint64_t id, const char *json);
void hub_ios_register_push_hooks(void (*request)(int32_t, uint64_t), void (*deliver)(uint64_t, const char *));
int32_t hub_ios_biometric(int32_t, const char *, const char *, const char *, const uint8_t *, uint8_t *);
void hub_ios_register_biometric(int32_t (*hook)(int32_t, const char *, const char *, const char *, const uint8_t *, uint8_t *));
void hub_ios_register_native_hooks(
    void (*install)(void *, const char *),
    void (*open_url)(const char *));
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
	    hub_ios_native_open_url);
	hub_ios_register_push_hooks(hub_ios_push_request, hub_ios_push_deliver);
	hub_ios_push_boot();
	hub_ios_register_biometric(hub_ios_biometric);
	ffi::start_app();
	return 0;
}

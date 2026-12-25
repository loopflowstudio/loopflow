#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <unistd.h>

pid_t lf_responsible_pid(void) {
    pid_t (*responsible)(pid_t) = dlsym(RTLD_DEFAULT, "responsibility_get_pid_responsible_for_pid");
    return responsible ? responsible(getpid()) : -1;
}

bool lf_bundle_display_name(const char *path, char *name, size_t capacity) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
        NSDictionary *info = [NSDictionary dictionaryWithContentsOfURL:url error:NULL];
        NSString *display = info[@"CFBundleDisplayName"];
        return [display isKindOfClass:NSString.class] && display.length > 0 &&
            [display getCString:name maxLength:capacity encoding:NSUTF8StringEncoding];
    }
}

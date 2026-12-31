#import <AVFoundation/AVFoundation.h>
#include <libproc.h>
#include <unistd.h>

// The desktop owns the TCC purpose string and must be our direct parent.
// Standalone helpers and test harnesses cannot trigger a permission prompt.
static bool bundled_parent(pid_t parent) {
    char path[PROC_PIDPATHINFO_MAXSIZE];
    if (parent <= 1 || proc_pidpath(parent, path, sizeof(path)) <= 0) return false;
    NSString *desktop = [NSString stringWithUTF8String:path];
    NSString *bin = desktop.stringByDeletingLastPathComponent;
    NSBundle *app = [NSBundle bundleWithPath:bin.stringByDeletingLastPathComponent.stringByDeletingLastPathComponent];
    id purpose = [app objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"];
    NSString *helper = [bin stringByAppendingPathComponent:@"rdp-helper"];
    return [app.bundleIdentifier isEqualToString:@"org.macremoteworkspace.desktop"] &&
           [app.executablePath isEqualToString:desktop] &&
           [desktop.lastPathComponent isEqualToString:@"workspace-desktop"] &&
           [helper isEqualToString:NSProcessInfo.processInfo.arguments.firstObject] &&
           [purpose isKindOfClass:NSString.class] && [purpose length] > 0;
}

bool rw_authorize_microphone(void) {
    @autoreleasepool {
        const pid_t parent = getppid();
        if (!bundled_parent(parent)) return false;
        // Stop even if a blocked network write prevents the pump seeing EOF.
        dispatch_source_t death = dispatch_source_create(DISPATCH_SOURCE_TYPE_PROC, parent,
            DISPATCH_PROC_EXIT, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0));
        if (!death) return false;
        static dispatch_source_t owner;
        owner = death;
        dispatch_source_set_event_handler(owner, ^{ _exit(1); });
        dispatch_resume(owner);
        if (getppid() != parent) return false;
        if (@available(macOS 10.14, *)) {
            if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] ==
                AVAuthorizationStatusNotDetermined) {
                dispatch_semaphore_t done = dispatch_semaphore_create(0);
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
                    (void)granted;
                    dispatch_semaphore_signal(done);
                }];
                if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 25 * NSEC_PER_SEC)))
                    return false;
            }
            return getppid() == parent &&
                [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] == AVAuthorizationStatusAuthorized;
        }
        return false;
    }
}

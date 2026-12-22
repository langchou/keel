#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Authorization status codes returned across FFI to Rust */
#define KEEL_NOTIFY_AUTH_UNBUNDLED      0
#define KEEL_NOTIFY_AUTH_NOT_DETERMINED 1
#define KEEL_NOTIFY_AUTH_DENIED         2
#define KEEL_NOTIFY_AUTH_AUTHORIZED     3
#define KEEL_NOTIFY_AUTH_PROVISIONAL    4
#define KEEL_NOTIFY_AUTH_UNKNOWN        5

/* Send result codes returned across FFI to Rust */
#define KEEL_NOTIFY_SEND_DELIVERED 0
#define KEEL_NOTIFY_SEND_UNBUNDLED 1
#define KEEL_NOTIFY_SEND_DENIED    2
#define KEEL_NOTIFY_SEND_PENDING   3
#define KEEL_NOTIFY_SEND_ERROR     (-1)

static void keel_write_cstr(char *buf, size_t buf_len, NSString * _Nullable text) {
    if (!buf || buf_len == 0) {
        return;
    }
    buf[0] = '\0';
    if (!text) {
        return;
    }
    const char *utf8 = [text UTF8String];
    if (!utf8) {
        return;
    }
    size_t len = strlen(utf8);
    size_t copy_len = len < (buf_len - 1) ? len : (buf_len - 1);
    /* Avoid splitting a multi-byte UTF-8 character if truncated */
    if (copy_len < len) {
        while (copy_len > 0 && ((unsigned char)utf8[copy_len] & 0xC0) == 0x80) {
            copy_len--;
        }
    }
    if (copy_len > 0) {
        memcpy(buf, utf8, copy_len);
    }
    buf[copy_len] = '\0';
}

static BOOL keel_wait_semaphore(dispatch_semaphore_t sem, uint32_t timeout_ms) {
    if (![NSThread isMainThread]) {
        dispatch_time_t deadline = dispatch_time(
            DISPATCH_TIME_NOW,
            (int64_t)timeout_ms * (int64_t)NSEC_PER_MSEC
        );
        return dispatch_semaphore_wait(sem, deadline) == 0;
    }

    /* Main-thread safe wait: pump runloop in short slices so macOS UI never deadlocks */
    NSDate *deadlineDate = [NSDate dateWithTimeIntervalSinceNow:(double)timeout_ms / 1000.0];
    while (YES) {
        if (dispatch_semaphore_wait(sem, DISPATCH_TIME_NOW) == 0) {
            return YES;
        }
        if ([deadlineDate timeIntervalSinceNow] <= 0.0) {
            return NO;
        }
        NSDate *slice = [NSDate dateWithTimeIntervalSinceNow:0.02];
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:slice];
    }
}

/*
 * CRITICAL macOS SAFETY GUARD:
 * Calling `[UNUserNotificationCenter currentNotificationCenter]` from an unbundled
 * executable (e.g. `cargo test`, `cargo run`, CLI tools without an `.app` bundle)
 * throws an NSInternalInconsistencyException ("bundleProxyForCurrentProcess is nil").
 * Always verify mainBundle has a non-empty bundleIdentifier and resides in a real
 * `.app` bundle before touching UNUserNotificationCenter.
 */
static BOOL keel_is_app_bundle(void) {
    @autoreleasepool {
        @try {
            NSBundle *bundle = [NSBundle mainBundle];
            if (!bundle) {
                return NO;
            }
            NSString *bundleId = [bundle bundleIdentifier];
            if (!bundleId || [bundleId length] == 0) {
                return NO;
            }
            NSURL *bundleURL = [bundle bundleURL];
            if (!bundleURL || ![bundleURL isFileURL]) {
                return NO;
            }
            NSString *bundlePath = [bundleURL path];
            if (!bundlePath || ![[bundlePath lowercaseString] hasSuffix:@".app"]) {
                return NO;
            }
            NSString *resolvedBundle = [bundlePath stringByResolvingSymlinksInPath];
            NSString *execPath = [bundle executablePath];
            if (!execPath || [execPath length] == 0) {
                return NO;
            }
            NSString *resolvedExec = [execPath stringByResolvingSymlinksInPath];
            NSString *contentsPrefix = [resolvedBundle stringByAppendingString:@"/Contents/"];
            if (![resolvedExec hasPrefix:contentsPrefix]) {
                return NO;
            }
            NSString *infoPlist = [resolvedBundle stringByAppendingPathComponent:@"Contents/Info.plist"];
            if (![[NSFileManager defaultManager] fileExistsAtPath:infoPlist]) {
                return NO;
            }
            return YES;
        } @catch (NSException *exception) {
            (void)exception;
            return NO;
        }
    }
}

API_AVAILABLE(macos(10.14))
@interface KeelNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation KeelNotificationDelegate

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions options))completionHandler {
    (void)center;
    (void)notification;
    UNNotificationPresentationOptions opts = UNNotificationPresentationOptionSound;
#if defined(__MAC_11_0) && __MAC_OS_X_VERSION_MAX_ALLOWED >= __MAC_11_0
    if (@available(macOS 11.0, *)) {
        opts |= UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList;
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        opts |= UNNotificationPresentationOptionAlert;
#pragma clang diagnostic pop
    }
#else
    opts |= UNNotificationPresentationOptionAlert;
#endif
    completionHandler(opts);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    (void)center;
    (void)response;
    completionHandler();
}

@end

API_AVAILABLE(macos(10.14))
static KeelNotificationDelegate *g_keel_notify_delegate = nil;

API_AVAILABLE(macos(10.14))
static UNUserNotificationCenter * _Nullable keel_notification_center_if_bundled(void) {
    if (!keel_is_app_bundle()) {
        return nil;
    }
    @try {
        UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
        if (center) {
            static dispatch_once_t onceToken;
            dispatch_once(&onceToken, ^{
                g_keel_notify_delegate = [[KeelNotificationDelegate alloc] init];
            });
            if (center.delegate == nil) {
                center.delegate = g_keel_notify_delegate;
            }
        }
        return center;
    } @catch (NSException *exception) {
        (void)exception;
        return nil;
    }
}

int32_t keel_macos_notify_is_bundled(void) {
    return keel_is_app_bundle() ? 1 : 0;
}

int32_t keel_macos_notify_bundle_id(char *buf, size_t buf_len) {
    if (buf && buf_len > 0) {
        buf[0] = '\0';
    }
    if (!keel_is_app_bundle()) {
        return 0;
    }
    @autoreleasepool {
        @try {
            NSString *bundleId = [[NSBundle mainBundle] bundleIdentifier];
            if (!bundleId || [bundleId length] == 0) {
                return 0;
            }
            keel_write_cstr(buf, buf_len, bundleId);
            return 1;
        } @catch (NSException *exception) {
            (void)exception;
            return 0;
        }
    }
}

int32_t keel_macos_notify_get_auth_status(void) {
    if (!keel_is_app_bundle()) {
        return KEEL_NOTIFY_AUTH_UNBUNDLED;
    }
    if (@available(macOS 10.14, *)) {
        @autoreleasepool {
            UNUserNotificationCenter *center = keel_notification_center_if_bundled();
            if (!center) {
                return KEEL_NOTIFY_AUTH_UNBUNDLED;
            }
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            __block int32_t resultStatus = KEEL_NOTIFY_AUTH_UNKNOWN;
            @try {
                [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings * _Nonnull settings) {
                    switch (settings.authorizationStatus) {
                        case UNAuthorizationStatusNotDetermined:
                            resultStatus = KEEL_NOTIFY_AUTH_NOT_DETERMINED;
                            break;
                        case UNAuthorizationStatusDenied:
                            resultStatus = KEEL_NOTIFY_AUTH_DENIED;
                            break;
                        case UNAuthorizationStatusAuthorized:
                            resultStatus = KEEL_NOTIFY_AUTH_AUTHORIZED;
                            break;
                        case UNAuthorizationStatusProvisional:
                            resultStatus = KEEL_NOTIFY_AUTH_PROVISIONAL;
                            break;
                        default:
                            resultStatus = KEEL_NOTIFY_AUTH_UNKNOWN;
                            break;
                    }
                    dispatch_semaphore_signal(sem);
                }];
            } @catch (NSException *exception) {
                (void)exception;
                return KEEL_NOTIFY_AUTH_UNKNOWN;
            }
            if (!keel_wait_semaphore(sem, 3000)) {
                return KEEL_NOTIFY_AUTH_UNKNOWN;
            }
            return resultStatus;
        }
    }
    return KEEL_NOTIFY_AUTH_UNKNOWN;
}

int32_t keel_macos_notify_request_auth(uint32_t timeout_ms, char *err_buf, size_t err_buf_len) {
    if (err_buf && err_buf_len > 0) {
        err_buf[0] = '\0';
    }
    if (!keel_is_app_bundle()) {
        return KEEL_NOTIFY_AUTH_UNBUNDLED;
    }
    if (@available(macOS 10.14, *)) {
        @autoreleasepool {
            UNUserNotificationCenter *center = keel_notification_center_if_bundled();
            if (!center) {
                return KEEL_NOTIFY_AUTH_UNBUNDLED;
            }
            uint32_t effective_timeout = timeout_ms == 0 ? 12000 : timeout_ms;
            if (effective_timeout > 60000) {
                effective_timeout = 60000;
            }

            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            __block BOOL blockGranted = NO;
            __block NSString *blockError = nil;

            UNAuthorizationOptions options =
                UNAuthorizationOptionAlert |
                UNAuthorizationOptionSound |
                UNAuthorizationOptionBadge;

            @try {
                [center requestAuthorizationWithOptions:options
                                      completionHandler:^(BOOL granted, NSError * _Nullable error) {
                    blockGranted = granted;
                    blockError = error ? [error localizedDescription] : nil;
                    dispatch_semaphore_signal(sem);
                }];
            } @catch (NSException *exception) {
                keel_write_cstr(err_buf, err_buf_len, [exception reason] ?: @"UNUserNotificationCenter exception");
                return KEEL_NOTIFY_AUTH_UNKNOWN;
            }

            if (keel_wait_semaphore(sem, effective_timeout)) {
                if (blockError) {
                    keel_write_cstr(err_buf, err_buf_len, blockError);
                }
                int32_t liveStatus = keel_macos_notify_get_auth_status();
                if (liveStatus != KEEL_NOTIFY_AUTH_UNKNOWN) {
                    return liveStatus;
                }
                return blockGranted ? KEEL_NOTIFY_AUTH_AUTHORIZED : KEEL_NOTIFY_AUTH_DENIED;
            }

            /* Timed out waiting for user decision on the top-right banner; re-query once */
            int32_t liveStatus = keel_macos_notify_get_auth_status();
            return liveStatus != KEEL_NOTIFY_AUTH_UNKNOWN ? liveStatus : KEEL_NOTIFY_AUTH_NOT_DETERMINED;
        }
    }
    return KEEL_NOTIFY_AUTH_UNKNOWN;
}

int32_t keel_macos_notify_send(
    const char *title,
    const char *body,
    const char * _Nullable subtitle,
    uint32_t auth_timeout_ms,
    char *err_buf,
    size_t err_buf_len
) {
    if (err_buf && err_buf_len > 0) {
        err_buf[0] = '\0';
    }
    if (!keel_is_app_bundle()) {
        return KEEL_NOTIFY_SEND_UNBUNDLED;
    }
    if (@available(macOS 10.14, *)) {
        @autoreleasepool {
            UNUserNotificationCenter *center = keel_notification_center_if_bundled();
            if (!center) {
                return KEEL_NOTIFY_SEND_UNBUNDLED;
            }

            int32_t authStatus = keel_macos_notify_get_auth_status();
            if (authStatus == KEEL_NOTIFY_AUTH_UNBUNDLED) {
                return KEEL_NOTIFY_SEND_UNBUNDLED;
            }
            if (authStatus == KEEL_NOTIFY_AUTH_NOT_DETERMINED) {
                authStatus = keel_macos_notify_request_auth(auth_timeout_ms, err_buf, err_buf_len);
            }
            if (authStatus == KEEL_NOTIFY_AUTH_UNBUNDLED) {
                return KEEL_NOTIFY_SEND_UNBUNDLED;
            }
            if (authStatus == KEEL_NOTIFY_AUTH_DENIED) {
                if (!err_buf || err_buf_len == 0 || err_buf[0] == '\0') {
                    keel_write_cstr(err_buf, err_buf_len, @"notification authorization denied");
                }
                return KEEL_NOTIFY_SEND_DENIED;
            }
            if (authStatus == KEEL_NOTIFY_AUTH_NOT_DETERMINED) {
                if (!err_buf || err_buf_len == 0 || err_buf[0] == '\0') {
                    keel_write_cstr(err_buf, err_buf_len, @"notification authorization pending user response");
                }
                return KEEL_NOTIFY_SEND_PENDING;
            }
            if (authStatus != KEEL_NOTIFY_AUTH_AUTHORIZED && authStatus != KEEL_NOTIFY_AUTH_PROVISIONAL) {
                if (!err_buf || err_buf_len == 0 || err_buf[0] == '\0') {
                    keel_write_cstr(err_buf, err_buf_len, @"unable to determine macOS notification authorization status");
                }
                return KEEL_NOTIFY_SEND_ERROR;
            }

            NSString *titleStr = title ? [NSString stringWithUTF8String:title] : nil;
            if (!titleStr || [titleStr length] == 0) {
                titleStr = @"Keel";
            }
            NSString *bodyStr = body ? [NSString stringWithUTF8String:body] : @"";
            if (!bodyStr) {
                bodyStr = @"";
            }
            NSString *subtitleStr = (subtitle && subtitle[0] != '\0')
                ? [NSString stringWithUTF8String:subtitle]
                : nil;

            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = titleStr;
            content.body = bodyStr;
            if (subtitleStr && [subtitleStr length] > 0) {
                content.subtitle = subtitleStr;
            }
            content.sound = [UNNotificationSound defaultSound];

            NSString *identifier = [[NSUUID UUID] UUIDString];
            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier
                                                                                  content:content
                                                                                  trigger:nil];

            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            __block NSString *blockError = nil;

            @try {
                [center addNotificationRequest:request withCompletionHandler:^(NSError * _Nullable error) {
                    blockError = error ? [error localizedDescription] : nil;
                    dispatch_semaphore_signal(sem);
                }];
            } @catch (NSException *exception) {
                keel_write_cstr(err_buf, err_buf_len, [exception reason] ?: @"addNotificationRequest exception");
                return KEEL_NOTIFY_SEND_ERROR;
            }

            if (!keel_wait_semaphore(sem, 5000)) {
                keel_write_cstr(err_buf, err_buf_len, @"timed out waiting for UNUserNotificationCenter delivery");
                return KEEL_NOTIFY_SEND_ERROR;
            }
            if (blockError) {
                keel_write_cstr(err_buf, err_buf_len, blockError);
                return KEEL_NOTIFY_SEND_ERROR;
            }
            return KEEL_NOTIFY_SEND_DELIVERED;
        }
    }
    keel_write_cstr(err_buf, err_buf_len, @"UNUserNotificationCenter requires macOS 10.14+");
    return KEEL_NOTIFY_SEND_ERROR;
}

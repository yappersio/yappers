#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <dispatch/dispatch.h>

// Called only on a Rust blocking worker. A new context prevents reuse of a previous unlock.
// 1 = authenticated, 0 = refused/cancelled, 2 = this platform cannot prompt.
int hub_recovery_user_presence(void) {
    @autoreleasepool {
        LAContext *context = [[LAContext alloc] init];
        NSError *error = nil;
        if (![context canEvaluatePolicy:LAPolicyDeviceOwnerAuthentication error:&error]) {
            // No configured device credential: the caller must require its UI confirmation.
            return error.code == LAErrorPasscodeNotSet ? 2 : 0;
        }
        NSString *language = NSLocale.preferredLanguages.firstObject;
        NSString *reason = [language hasPrefix:@"tr"]
            ? @"Hesabının kurtarma kelimelerini göster."
            : @"Show your account recovery words.";
        dispatch_semaphore_t finished = dispatch_semaphore_create(0);
        __block BOOL authenticated = NO;
        [context evaluatePolicy:LAPolicyDeviceOwnerAuthentication localizedReason:reason
            reply:^(BOOL success, NSError *failure) {
                (void)failure;
                authenticated = success;
                dispatch_semaphore_signal(finished);
            }];
        dispatch_semaphore_wait(finished, DISPATCH_TIME_FOREVER);
        [context invalidate];
        return authenticated ? 1 : 0;
    }
}

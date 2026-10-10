#import <Foundation/Foundation.h>
#include <stdbool.h>

bool hub_ios_exclude_from_backup(const char *path) {
    @autoreleasepool {
        if (!path) return false;
        NSString *directory = [NSString stringWithUTF8String:path];
        if (!directory) return false;
        NSURL *url = [NSURL fileURLWithPath:directory isDirectory:YES];
        NSError *error = nil;
        if (![url setResourceValue:@YES forKey:NSURLIsExcludedFromBackupKey error:&error]) {
            NSLog(@"Yappers: ios_backup_exclusion_failed (attribute write)");
            return false;
        }
        // Read through a fresh URL so an unsupported/no-op write cannot look successful.
        NSNumber *excluded = nil;
        NSURL *verified = [NSURL fileURLWithPath:directory isDirectory:YES];
        if (![verified getResourceValue:&excluded forKey:NSURLIsExcludedFromBackupKey error:&error]
            || !excluded.boolValue) {
            NSLog(@"Yappers: ios_backup_exclusion_failed (attribute verification)");
            return false;
        }
        return true;
    }
}

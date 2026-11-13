// L10: while the app lock is on, iOS's app-switcher snapshot shows a blur, not the content.
#import <UIKit/UIKit.h>
#include <stdbool.h>

static BOOL hubCoverWanted = NO;
static UIView *hubCover = nil;
static id hubResignObserver = nil;
static id hubActiveObserver = nil;

static UIWindow *hubKeyWindow(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (window.isKeyWindow) return window;
        }
    }
    return nil;
}

static void hubShowCover(void) {
    if (!hubCoverWanted || hubCover) return;
    UIWindow *window = hubKeyWindow();
    if (!window) return;
    UIVisualEffectView *cover = [[UIVisualEffectView alloc]
        initWithEffect:[UIBlurEffect effectWithStyle:UIBlurEffectStyleSystemMaterial]];
    cover.frame = window.bounds;
    cover.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    [window addSubview:cover];
    hubCover = cover;
}

static void hubHideCover(void) {
    [hubCover removeFromSuperview];
    hubCover = nil;
}

void hub_ios_privacy_cover(bool enabled) {
    dispatch_async(dispatch_get_main_queue(), ^{
        hubCoverWanted = enabled;
        if (!hubResignObserver) {
            NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
            hubResignObserver = [center addObserverForName:UIApplicationWillResignActiveNotification
                                                    object:nil
                                                     queue:NSOperationQueue.mainQueue
                                                usingBlock:^(NSNotification *note) { hubShowCover(); }];
            hubActiveObserver = [center addObserverForName:UIApplicationDidBecomeActiveNotification
                                                    object:nil
                                                     queue:NSOperationQueue.mainQueue
                                                usingBlock:^(NSNotification *note) { hubHideCover(); }];
        }
        if (!enabled) hubHideCover();
    });
}

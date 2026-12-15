// rig's CPU-drawn preview. Loaded into a Debug app on an iOS simulator
// (SIMCTL_CHILD_DYLD_INSERT_LIBRARIES) when the Mac cannot show the
// simulator's screen: on old GPUs (an Intel HD 4000) the simulator's
// compositor draws black, but the app still lays out and draws its layers.
// This draws the app's windows on the CPU (CALayer renderInContext: no
// GPU, no render server) a few times a second and writes each changed
// frame to $RIG_FRAMES_DIR/frame.png, which rigd sends to the preview.
//
// Content drawn with Metal (games, maps, video) stays blank; UIKit and
// SwiftUI views appear. Nothing happens without RIG_FRAMES_DIR.

#import <UIKit/UIKit.h>
#import <QuartzCore/QuartzCore.h>

static NSString *rigDir;
static NSData *rigLast;
static NSTimer *rigTimer;

// The windows to draw, back to front: every visible window of the
// foreground scene (alerts and sheets live in windows of their own).
static NSArray<UIWindow *> *rigWindows(void) {
    UIWindowScene *best = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        UIWindowScene *ws = (UIWindowScene *)scene;
        if (best == nil || ws.activationState == UISceneActivationStateForegroundActive) best = ws;
    }
    NSMutableArray *out = [NSMutableArray array];
    for (UIWindow *w in best.windows) {
        if (!w.hidden && w.alpha > 0.01) [out addObject:w];
    }
    [out sortUsingComparator:^NSComparisonResult(UIWindow *a, UIWindow *b) {
        return a.windowLevel < b.windowLevel ? NSOrderedAscending
             : a.windowLevel > b.windowLevel ? NSOrderedDescending : NSOrderedSame;
    }];
    return out;
}

static void rigCapture(void) {
    NSArray<UIWindow *> *windows = rigWindows();
    if (windows.count == 0) return;
    UIScreen *screen = windows.firstObject.windowScene.screen;
    CGRect bounds = screen.bounds;
    if (CGRectIsEmpty(bounds)) return;

    UIGraphicsImageRendererFormat *format = [UIGraphicsImageRendererFormat preferredFormat];
    format.scale = screen.scale;
    format.opaque = YES;
    UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithBounds:bounds format:format];
    NSData *png = [renderer PNGDataWithActions:^(UIGraphicsImageRendererContext *ctx) {
        CGContextRef cg = ctx.CGContext;
        [UIColor.blackColor setFill];
        UIRectFill(bounds);
        for (UIWindow *w in windows) {
            CGContextSaveGState(cg);
            CGPoint origin = [w convertPoint:CGPointZero toCoordinateSpace:screen.coordinateSpace];
            CGContextTranslateCTM(cg, origin.x, origin.y);
            // The model layers: what the app last committed, drawn here.
            [w.layer renderInContext:cg];
            CGContextRestoreGState(cg);
        }
    }];
    if (png.length == 0 || [png isEqualToData:rigLast]) return;
    rigLast = png;
    NSString *tmp = [rigDir stringByAppendingPathComponent:@"frame.png.tmp"];
    NSString *dst = [rigDir stringByAppendingPathComponent:@"frame.png"];
    if ([png writeToFile:tmp atomically:NO]) {
        rename(tmp.fileSystemRepresentation, dst.fileSystemRepresentation);
    }
}

static void rigStart(void) {
    if (rigTimer) return;
    double fps = [NSProcessInfo.processInfo.environment[@"RIG_FRAMES_FPS"] doubleValue];
    if (fps <= 0 || fps > 30) fps = 5;
    rigTimer = [NSTimer scheduledTimerWithTimeInterval:1.0 / fps
                                               repeats:YES
                                                 block:^(NSTimer *t) { @autoreleasepool { rigCapture(); } }];
    // Keep drawing while the user scrolls (the run loop is then in
    // tracking mode).
    [NSRunLoop.mainRunLoop addTimer:rigTimer forMode:NSRunLoopCommonModes];
    NSLog(@"rig: CPU-drawn preview on, %.0f frames a second, to %@", fps, rigDir);
}

__attribute__((constructor)) static void rigLoad(void) {
    NSString *dir = NSProcessInfo.processInfo.environment[@"RIG_FRAMES_DIR"];
    if (dir.length == 0) return;
    [NSFileManager.defaultManager createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
    rigDir = [dir copy];
    [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationDidFinishLaunchingNotification
                                                    object:nil
                                                     queue:NSOperationQueue.mainQueue
                                                usingBlock:^(NSNotification *n) { rigStart(); }];
}

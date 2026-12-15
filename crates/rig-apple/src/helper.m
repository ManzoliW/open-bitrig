// rig's in-app helper. Loaded into a Debug app on an iOS simulator
// (SIMCTL_CHILD_DYLD_INSERT_LIBRARIES) by `rig run`; the app's code is not
// changed. It does two things, each only when rigd asks for it:
//
// - The CPU-drawn preview (RIG_FRAMES=1): on old GPUs (an Intel HD 4000)
//   the simulator's compositor draws black, but the app still lays out and
//   draws its layers. This draws the app's windows on the CPU (CALayer
//   renderInContext: no GPU, no render server) a few times a second and
//   writes each changed frame to $RIG_DIR/frame.png. Content drawn with
//   Metal (games, maps, video) stays blank.
//
// - UI control (RIG_CONTROL_TOKEN set): a small server on 127.0.0.1 that
//   rigd asks for the app's accessibility elements and acts on them: tap,
//   fill, type, press, scroll. Its port goes to $RIG_DIR/control.json.
//   One request per connection, a JSON line each way, the token in each
//   request. Actions use public UIKit and accessibility calls
//   (accessibilityActivate, UIControl actions, UITextInput), so they work
//   on any Mac and also when the screen draws black; they reach the app's
//   own windows only, not system alerts or the keyboard. The one private
//   call is the switch that makes SwiftUI build its accessibility elements
//   (as UI tests do), looked up at run time.
//
// Nothing happens without RIG_DIR. See docs/decisions/013 and 014.

#import <UIKit/UIKit.h>
#import <QuartzCore/QuartzCore.h>
#import <arpa/inet.h>
#import <netinet/in.h>
#import <sys/socket.h>
#import <unistd.h>
#import <dlfcn.h>

static NSString *rigDir;

// The foreground scene's visible windows, back to front (alerts and
// sheets live in windows of their own).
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

static void rigWriteFile(NSString *name, NSData *data) {
    NSString *tmp = [rigDir stringByAppendingPathComponent:[name stringByAppendingString:@".tmp"]];
    NSString *dst = [rigDir stringByAppendingPathComponent:name];
    if ([data writeToFile:tmp atomically:NO]) {
        rename(tmp.fileSystemRepresentation, dst.fileSystemRepresentation);
    }
}

// ------------------------------------------------------ CPU-drawn preview

static NSData *rigLast;
static NSTimer *rigTimer;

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
    rigWriteFile(@"frame.png", png);
}

static void rigStartFrames(void) {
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

// ------------------------------------------------- accessibility elements

// The newest snapshot's refs (e1, e2, ...), held weakly: an element that
// went away is reported as gone, not acted on.
static NSMapTable<NSString *, id> *rigRefs;
static NSInteger rigNextRef;

static NSString *rigString(id value) {
    return [value isKindOfClass:NSString.class] ? value
         : [value isKindOfClass:NSAttributedString.class] ? [value string] : @"";
}

static NSString *rigIdentifier(id element) {
    if ([element respondsToSelector:@selector(accessibilityIdentifier)]) {
        return rigString([element accessibilityIdentifier]);
    }
    return @"";
}

static BOOL rigIsTextInput(id element) {
    return [element isKindOfClass:UITextField.class] || [element isKindOfClass:UITextView.class]
        || [element isKindOfClass:UISearchBar.class];
}

static NSString *rigRole(id element) {
    UIAccessibilityTraits t = [element accessibilityTraits];
    if (rigIsTextInput(element) || (t & UIAccessibilityTraitSearchField)) return @"textfield";
    if ([element isKindOfClass:UISwitch.class]) return @"switch";
    if ([element isKindOfClass:UISlider.class] || (t & UIAccessibilityTraitAdjustable)) return @"adjustable";
    if (t & UIAccessibilityTraitLink) return @"link";
    if (t & UIAccessibilityTraitButton) return @"button";
    if (t & UIAccessibilityTraitTabBar) return @"tabbar";
    if (t & UIAccessibilityTraitHeader) return @"heading";
    if (t & UIAccessibilityTraitKeyboardKey) return @"key";
    if (t & UIAccessibilityTraitImage) return @"image";
    if (t & UIAccessibilityTraitStaticText) return @"text";
    if ([element isKindOfClass:UIControl.class]) return @"control";
    return @"element";
}

static BOOL rigVisible(id node) {
    if ([node isKindOfClass:UIView.class]) {
        UIView *v = node;
        if (v.hidden || v.alpha < 0.01) return NO;
    }
    if ([node respondsToSelector:@selector(accessibilityElementsHidden)] && [node accessibilityElementsHidden]) return NO;
    return YES;
}

// The accessibility elements under `node`, in reading order: the elements
// VoiceOver would visit. SwiftUI's views appear through their hosting
// view's accessibilityElements.
static void rigCollect(id node, NSMutableArray *out, NSInteger depth) {
    if (node == nil || depth > 60 || !rigVisible(node)) return;
    if ([node isAccessibilityElement]) {
        [out addObject:node];
        return;
    }
    NSArray *children = nil;
    if ([node respondsToSelector:@selector(accessibilityElements)]) children = [node accessibilityElements];
    if (children.count == 0 && [node respondsToSelector:@selector(accessibilityElementCount)]) {
        NSInteger count = [node accessibilityElementCount];
        if (count > 0 && count != NSNotFound) {
            NSMutableArray *list = [NSMutableArray array];
            for (NSInteger i = 0; i < count; i++) {
                id child = [node accessibilityElementAtIndex:i];
                if (child) [list addObject:child];
            }
            children = list;
        }
    }
    if (children.count == 0 && [node isKindOfClass:UIView.class]) children = [node subviews];
    for (id child in children) rigCollect(child, out, depth + 1);
}

// Every element on screen, back to front by window.
static NSArray *rigElements(void) {
    NSMutableArray *all = [NSMutableArray array];
    for (UIWindow *w in rigWindows()) {
        NSMutableArray *found = [NSMutableArray array];
        rigCollect(w, found, 0);
        CGRect screen = w.windowScene.screen.bounds;
        for (id e in found) {
            CGRect f = [e accessibilityFrame];
            if (!isfinite(f.origin.x) || !isfinite(f.origin.y) || !isfinite(f.size.width)
                || !isfinite(f.size.height) || CGRectIsEmpty(f) || !CGRectIntersectsRect(f, screen)) continue;
            [all addObject:e];
        }
    }
    return all;
}

static BOOL rigFocused(id element) {
    return [element isKindOfClass:UIResponder.class] && [element isFirstResponder];
}

static NSDictionary *rigSnapshot(void) {
    rigRefs = [NSMapTable strongToWeakObjectsMapTable];
    rigNextRef = 0;
    NSMutableArray *elements = [NSMutableArray array];
    for (id e in rigElements()) {
        NSString *ref = [NSString stringWithFormat:@"e%ld", (long)++rigNextRef];
        [rigRefs setObject:e forKey:ref];
        CGRect f = [e accessibilityFrame];
        UIAccessibilityTraits t = [e accessibilityTraits];
        NSString *value = rigString([e accessibilityValue]);
        if (value.length == 0 && [e isKindOfClass:UITextField.class]) value = ((UITextField *)e).text ?: @"";
        [elements addObject:@{
            @"ref": ref,
            @"role": rigRole(e),
            @"label": rigString([e accessibilityLabel]),
            @"value": value,
            @"id": rigIdentifier(e),
            @"frame": @{@"x": @(f.origin.x), @"y": @(f.origin.y), @"width": @(f.size.width), @"height": @(f.size.height)},
            @"enabled": (t & UIAccessibilityTraitNotEnabled) ? @NO : @YES,
            @"selected": (t & UIAccessibilityTraitSelected) ? @YES : @NO,
            @"focused": rigFocused(e) ? @YES : @NO,
        }];
    }
    UIScreen *screen = rigWindows().lastObject.windowScene.screen ?: UIScreen.mainScreen;
    return @{
        @"app": NSBundle.mainBundle.bundleIdentifier ?: @"",
        @"screen": @{@"width": @(screen.bounds.size.width), @"height": @(screen.bounds.size.height), @"scale": @(screen.scale)},
        @"elements": elements,
    };
}

// ---------------------------------------------------------------- targets

static NSString *rigDescribe(id e) {
    NSString *label = rigString([e accessibilityLabel]);
    if (label.length == 0) label = rigString([e accessibilityValue]);
    if (label.length == 0) label = rigIdentifier(e);
    return label.length ? [NSString stringWithFormat:@"%@ \"%@\"", rigRole(e), label] : rigRole(e);
}

static BOOL rigMatches(NSString *have, NSString *want, BOOL exact) {
    if (have.length == 0) return NO;
    return exact ? [have caseInsensitiveCompare:want] == NSOrderedSame
                 : [have rangeOfString:want options:NSCaseInsensitiveSearch].location != NSNotFound;
}

static CGPoint rigPoint(NSDictionary *target, BOOL *found) {
    id x = target[@"x"], y = target[@"y"];
    *found = [x isKindOfClass:NSNumber.class] && [y isKindOfClass:NSNumber.class];
    if (!*found) return CGPointZero;
    CGPoint p = CGPointMake([x doubleValue], [y doubleValue]);
    if ([target[@"relative"] boolValue]) {
        CGRect screen = (rigWindows().lastObject.windowScene.screen ?: UIScreen.mainScreen).bounds;
        p = CGPointMake(p.x * screen.size.width, p.y * screen.size.height);
    }
    return p;
}

// The element a target names, front-most first; nil with *error set.
static id rigResolve(NSDictionary *target, NSString **error) {
    if (![target isKindOfClass:NSDictionary.class]) {
        *error = @"say which element: ref, text, id or x and y";
        return nil;
    }
    NSString *ref = target[@"ref"];
    if ([ref isKindOfClass:NSString.class] && ref.length) {
        id e = [rigRefs objectForKey:ref];
        if (!e) *error = [NSString stringWithFormat:@"%@ is gone (or from an older snapshot); take a new snapshot", ref];
        return e;
    }
    NSArray *elements = rigElements().reverseObjectEnumerator.allObjects;
    NSString *ident = target[@"id"];
    if ([ident isKindOfClass:NSString.class] && ident.length) {
        for (id e in elements) if ([rigIdentifier(e) isEqualToString:ident]) return e;
        *error = [NSString stringWithFormat:@"no element with id \"%@\"", ident];
        return nil;
    }
    NSString *text = target[@"text"];
    if ([text isKindOfClass:NSString.class] && text.length) {
        for (NSNumber *exact in @[@YES, @NO]) {
            for (id e in elements) {
                if (rigMatches(rigString([e accessibilityLabel]), text, exact.boolValue)
                    || rigMatches(rigString([e accessibilityValue]), text, exact.boolValue)) return e;
            }
        }
        *error = [NSString stringWithFormat:@"no element shows \"%@\"", text];
        return nil;
    }
    BOOL hasPoint = NO;
    CGPoint p = rigPoint(target, &hasPoint);
    if (hasPoint) {
        // The smallest element under the point, in the front-most window
        // that has one.
        id best = nil;
        CGFloat area = CGFLOAT_MAX;
        UIWindow *bestWindow = nil;
        for (id e in elements) {
            CGRect f = [e accessibilityFrame];
            if (!CGRectContainsPoint(f, p)) continue;
            UIWindow *w = [e isKindOfClass:UIView.class] ? ((UIView *)e).window : nil;
            if (best && bestWindow && w && w != bestWindow) continue;
            if (f.size.width * f.size.height < area) {
                best = e;
                area = f.size.width * f.size.height;
                bestWindow = w;
            }
        }
        if (!best) *error = [NSString stringWithFormat:@"no element at %.0f, %.0f", p.x, p.y];
        return best;
    }
    *error = @"say which element: ref, text, id or x and y";
    return nil;
}

// The view under a screen point, front-most window first.
static UIView *rigHit(CGPoint p) {
    for (UIWindow *w in rigWindows().reverseObjectEnumerator) {
        CGPoint local = [w convertPoint:p fromCoordinateSpace:w.windowScene.screen.coordinateSpace];
        UIView *hit = [w hitTest:local withEvent:nil];
        if (hit) return hit;
    }
    return nil;
}

static CGPoint rigCenter(id e) {
    if ([e respondsToSelector:@selector(accessibilityActivationPoint)]) {
        CGPoint p = [e accessibilityActivationPoint];
        if (!CGPointEqualToPoint(p, CGPointZero)) return p;
    }
    CGRect f = [e accessibilityFrame];
    return CGPointMake(CGRectGetMidX(f), CGRectGetMidY(f));
}

// The view behind an element: itself, or the view under its centre.
static UIView *rigView(id e) {
    return [e isKindOfClass:UIView.class] ? e : rigHit(rigCenter(e));
}

static id rigAncestor(UIView *v, Class cls) {
    for (; v; v = v.superview) if ([v isKindOfClass:cls]) return v;
    return nil;
}

static UIView<UITextInput> *rigTextInput(UIView *v) {
    if (!v) return nil;
    if ([v isKindOfClass:UISearchBar.class]) return ((UISearchBar *)v).searchTextField;
    for (UIView *a = v; a; a = a.superview) {
        if ([a isKindOfClass:UITextField.class] || [a isKindOfClass:UITextView.class]) return (id)a;
    }
    // A wrapper around the field (SwiftUI's TextField): look inside.
    NSMutableArray *queue = [NSMutableArray arrayWithObject:v];
    while (queue.count) {
        UIView *next = queue.firstObject;
        [queue removeObjectAtIndex:0];
        if ([next isKindOfClass:UITextField.class] || [next isKindOfClass:UITextView.class]) return (id)next;
        [queue addObjectsFromArray:next.subviews];
    }
    return nil;
}

static UIResponder *rigFirstResponder(UIView *v) {
    if (v.isFirstResponder) return v;
    for (UIView *child in v.subviews) {
        UIResponder *found = rigFirstResponder(child);
        if (found) return found;
    }
    return nil;
}

static UIResponder *rigFocus(void) {
    for (UIWindow *w in rigWindows().reverseObjectEnumerator) {
        UIResponder *found = rigFirstResponder(w);
        if (found) return found;
    }
    return nil;
}

// ---------------------------------------------------------------- actions

static NSString *rigTapElement(id e, NSString **error) {
    NSString *what = rigDescribe(e);
    if ([e accessibilityTraits] & UIAccessibilityTraitNotEnabled) {
        *error = [NSString stringWithFormat:@"%@ is disabled", what];
        return nil;
    }
    UIView *view = rigView(e);
    UIView<UITextInput> *field = rigIsTextInput(e) ? rigTextInput(view) : nil;
    if (field) {
        [field becomeFirstResponder];
        return [NSString stringWithFormat:@"focused %@", what];
    }
    UISwitch *toggle = rigAncestor(view, UISwitch.class);
    if (toggle && toggle.enabled) {
        [toggle setOn:!toggle.on animated:YES];
        [toggle sendActionsForControlEvents:UIControlEventValueChanged];
        return [NSString stringWithFormat:@"turned %@ %@", what, toggle.on ? @"on" : @"off"];
    }
    // SwiftUI's and custom elements do their own default action.
    if (![e isKindOfClass:UIView.class] && [e accessibilityActivate]) {
        return [NSString stringWithFormat:@"tapped %@", what];
    }
    UIControl *control = rigAncestor(view, UIControl.class);
    if (control && control.enabled) {
        [control sendActionsForControlEvents:UIControlEventTouchUpInside];
        return [NSString stringWithFormat:@"tapped %@", what];
    }
    UITableViewCell *row = rigAncestor(view, UITableViewCell.class);
    UITableView *table = rigAncestor(row, UITableView.class);
    NSIndexPath *path = row ? [table indexPathForCell:row] : nil;
    if (path && [table.delegate respondsToSelector:@selector(tableView:didSelectRowAtIndexPath:)]) {
        [table selectRowAtIndexPath:path animated:NO scrollPosition:UITableViewScrollPositionNone];
        [table.delegate tableView:table didSelectRowAtIndexPath:path];
        return [NSString stringWithFormat:@"tapped %@", what];
    }
    UICollectionViewCell *cell = rigAncestor(view, UICollectionViewCell.class);
    UICollectionView *grid = rigAncestor(cell, UICollectionView.class);
    path = cell ? [grid indexPathForCell:cell] : nil;
    if (path && [grid.delegate respondsToSelector:@selector(collectionView:didSelectItemAtIndexPath:)]) {
        [grid selectItemAtIndexPath:path animated:NO scrollPosition:UICollectionViewScrollPositionNone];
        [grid.delegate collectionView:grid didSelectItemAtIndexPath:path];
        return [NSString stringWithFormat:@"tapped %@", what];
    }
    if ([e accessibilityActivate] || (view && view != e && [view accessibilityActivate])) {
        return [NSString stringWithFormat:@"tapped %@", what];
    }
    *error = [NSString stringWithFormat:@"%@ does not respond to a tap rig can make (no button action, "
                                        @"control or row under it)", what];
    return nil;
}

static void rigReplaceText(UIView<UITextInput> *field, NSString *text) {
    UITextRange *all = [field textRangeFromPosition:field.beginningOfDocument toPosition:field.endOfDocument];
    if (all && !all.isEmpty) {
        field.selectedTextRange = all;
        // Typing over a selection, as the keyboard does: delegates, SwiftUI
        // bindings and change notifications all see it.
        if (text.length == 0) [field deleteBackward];
    }
    if (text.length) [field insertText:text];
}

static NSString *rigFill(id e, NSString *text, NSString **error) {
    UIView<UITextInput> *field = rigTextInput(rigView(e));
    if (!field) {
        *error = [NSString stringWithFormat:@"%@ is not a text field", rigDescribe(e)];
        return nil;
    }
    [field becomeFirstResponder];
    rigReplaceText(field, text);
    return [NSString stringWithFormat:@"filled %@", rigDescribe(e)];
}

static NSString *rigPress(NSString *key, NSString **error) {
    UIResponder *focus = rigFocus();
    NSString *k = key.lowercaseString;
    if ([k isEqualToString:@"escape"] || [k isEqualToString:@"dismiss"]) {
        [focus resignFirstResponder];
        return @"dismissed the keyboard";
    }
    if (![focus conformsToProtocol:@protocol(UIKeyInput)]) {
        *error = @"nothing has the keyboard focus; tap or fill a text field first";
        return nil;
    }
    id<UIKeyInput> input = (id<UIKeyInput>)focus;
    if ([k isEqualToString:@"return"] || [k isEqualToString:@"enter"]) {
        if ([focus isKindOfClass:UITextField.class]) {
            UITextField *field = (UITextField *)focus;
            BOOL go = YES;
            if ([field.delegate respondsToSelector:@selector(textFieldShouldReturn:)]) {
                go = [field.delegate textFieldShouldReturn:field];
            }
            if (go) [field sendActionsForControlEvents:UIControlEventEditingDidEndOnExit];
        } else {
            [input insertText:@"\n"];
        }
        return @"pressed return";
    }
    if ([k isEqualToString:@"delete"] || [k isEqualToString:@"backspace"]) {
        [input deleteBackward];
        return @"pressed delete";
    }
    if ([k isEqualToString:@"tab"]) {
        [input insertText:@"\t"];
        return @"pressed tab";
    }
    if ([k isEqualToString:@"space"]) {
        [input insertText:@" "];
        return @"pressed space";
    }
    *error = [NSString stringWithFormat:@"unknown key \"%@\"; use return, delete, tab, space or escape", key];
    return nil;
}

static NSString *rigType(NSString *text, NSString **error) {
    UIResponder *focus = rigFocus();
    if (![focus conformsToProtocol:@protocol(UIKeyInput)]) {
        *error = @"nothing has the keyboard focus; tap or fill a text field first";
        return nil;
    }
    [(id<UIKeyInput>)focus insertText:text];
    return [NSString stringWithFormat:@"typed %lu characters", (unsigned long)text.length];
}

// The scroll view to move: the one under a point, the target's, else the
// largest on screen.
static UIScrollView *rigScrollView(id e, UIView *at) {
    if (at) return rigAncestor(at, UIScrollView.class);
    if (e) return rigAncestor(rigView(e), UIScrollView.class);
    UIScrollView *best = nil;
    CGFloat area = 0;
    NSMutableArray *queue = [NSMutableArray arrayWithArray:rigWindows()];
    while (queue.count) {
        UIView *v = queue.lastObject;
        [queue removeLastObject];
        if (v.hidden || v.alpha < 0.01) continue;
        if ([v isKindOfClass:UIScrollView.class] && ((UIScrollView *)v).scrollEnabled
            && ![v isKindOfClass:UITextView.class]) {
            CGFloat a = v.bounds.size.width * v.bounds.size.height;
            if (a > area) { best = (UIScrollView *)v; area = a; }
        }
        [queue addObjectsFromArray:v.subviews];
    }
    return best;
}

static NSString *rigScroll(id e, UIView *at, NSString *direction, NSString **error) {
    UIScrollView *sv = rigScrollView(e, at);
    if (!sv) {
        *error = e ? [NSString stringWithFormat:@"%@ is not in a scroll view", rigDescribe(e)]
               : at ? @"nothing scrolls there"
                    : @"nothing on screen scrolls";
        return nil;
    }
    UIEdgeInsets inset = sv.adjustedContentInset;
    CGPoint o = sv.contentOffset;
    CGFloat dx = 0, dy = 0;
    NSString *d = direction.lowercaseString;
    if ([d isEqualToString:@"down"]) dy = 1;
    else if ([d isEqualToString:@"up"]) dy = -1;
    else if ([d isEqualToString:@"right"]) dx = 1;
    else if ([d isEqualToString:@"left"]) dx = -1;
    else {
        *error = [NSString stringWithFormat:@"unknown direction \"%@\"; use up, down, left or right", direction];
        return nil;
    }
    // Most of a page, as a swipe would: some of what was shown stays.
    CGFloat minX = -inset.left, minY = -inset.top;
    CGFloat maxX = MAX(minX, sv.contentSize.width - sv.bounds.size.width + inset.right);
    CGFloat maxY = MAX(minY, sv.contentSize.height - sv.bounds.size.height + inset.bottom);
    CGPoint to = CGPointMake(MIN(maxX, MAX(minX, o.x + dx * sv.bounds.size.width * 0.8)),
                             MIN(maxY, MAX(minY, o.y + dy * sv.bounds.size.height * 0.8)));
    if (CGPointEqualToPoint(to, o)) return [NSString stringWithFormat:@"already at the end; nothing more %@", d];
    [sv setContentOffset:to animated:NO];
    return [NSString stringWithFormat:@"scrolled %@", d];
}

static NSDictionary *rigPerform(NSDictionary *request) {
    NSString *action = request[@"action"];
    NSString *error = nil;
    id result = nil;
    if (![action isKindOfClass:NSString.class]) action = @"";
    if ([action isEqualToString:@"snapshot"]) {
        result = rigSnapshot();
    } else if ([action isEqualToString:@"tap"]) {
        id e = rigResolve(request[@"target"], &error);
        if (e) result = rigTapElement(e, &error);
    } else if ([action isEqualToString:@"fill"]) {
        id e = rigResolve(request[@"target"], &error);
        if (e) result = rigFill(e, rigString(request[@"text"]), &error);
    } else if ([action isEqualToString:@"type"]) {
        result = rigType(rigString(request[@"text"]), &error);
    } else if ([action isEqualToString:@"press"]) {
        result = rigPress(rigString(request[@"key"]), &error);
    } else if ([action isEqualToString:@"scroll"]) {
        NSDictionary *target = request[@"target"];
        id e = nil;
        UIView *at = nil;
        if ([target isKindOfClass:NSDictionary.class]) {
            // A bare point (a mouse wheel over the preview): whatever
            // scrolls there, element or not.
            BOOL hasPoint = NO;
            CGPoint p = rigPoint(target, &hasPoint);
            BOOL named = target[@"ref"] || target[@"text"] || target[@"id"];
            if (hasPoint && !named) {
                at = rigHit(p);
                if (!at) error = [NSString stringWithFormat:@"nothing at %.0f, %.0f", p.x, p.y];
            } else {
                e = rigResolve(target, &error);
            }
        }
        if (!error) result = rigScroll(e, at, rigString(request[@"direction"]), &error);
    } else {
        error = [NSString stringWithFormat:@"unknown action \"%@\"", action];
    }
    if (result) return @{@"ok": @YES, @"result": result};
    return @{@"ok": @NO, @"error": error ?: @"failed"};
}

// SwiftUI builds its accessibility elements only while something asks for
// them (VoiceOver, or UI tests). Turn on the switch XCTest and KIF use, in
// the simulator's own libAccessibility; looked up at run time, so a
// runtime without it just gives UIKit's elements.
static void rigEnableAccessibility(void) {
    void *ax = dlopen("/usr/lib/libAccessibility.dylib", RTLD_LAZY | RTLD_LOCAL);
    if (!ax) {
        NSLog(@"rig: no libAccessibility; SwiftUI elements may be missing");
        return;
    }
    void (*setAutomation)(int) = (void (*)(int))dlsym(ax, "_AXSSetAutomationEnabled");
    if (setAutomation) setAutomation(1);
    void (*setApp)(int) = (void (*)(int))dlsym(ax, "_AXSApplicationAccessibilitySetEnabled");
    if (setApp) setApp(1);
    if (!setAutomation && !setApp) NSLog(@"rig: cannot turn on accessibility; SwiftUI elements may be missing");
}

// ------------------------------------------------------------- the server

static NSString *rigToken;

static void rigSend(int fd, NSDictionary *reply) {
    NSMutableData *data = nil;
    @try {
        data = [[NSJSONSerialization dataWithJSONObject:reply options:0 error:nil] mutableCopy];
    } @catch (NSException *e) {
        data = nil;
    }
    if (!data) data = [@"{\"ok\":false,\"error\":\"unreadable reply\"}" dataUsingEncoding:NSUTF8StringEncoding].mutableCopy;
    [data appendBytes:"\n" length:1];
    const char *p = data.bytes;
    size_t left = data.length;
    while (left > 0) {
        ssize_t n = send(fd, p, left, 0);
        if (n <= 0) break;
        p += n;
        left -= (size_t)n;
    }
}

static void rigHandle(int fd) {
    @autoreleasepool {
        struct timeval wait = {.tv_sec = 10};
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &wait, sizeof wait);
        int one = 1;
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
        NSMutableData *line = [NSMutableData data];
        char buf[4096];
        while (line.length < (1 << 20)) {
            ssize_t n = recv(fd, buf, sizeof buf, 0);
            if (n <= 0) break;
            char *nl = memchr(buf, '\n', (size_t)n);
            [line appendBytes:buf length:nl ? (NSUInteger)(nl - buf) : (NSUInteger)n];
            if (nl) break;
        }
        NSDictionary *request = [NSJSONSerialization JSONObjectWithData:line options:0 error:nil];
        NSDictionary *reply;
        if (![request isKindOfClass:NSDictionary.class]) {
            reply = @{@"ok": @NO, @"error": @"not a JSON object"};
        } else if (![rigString(request[@"token"]) isEqualToString:rigToken]) {
            reply = @{@"ok": @NO, @"error": @"wrong token"};
        } else {
            __block NSDictionary *done;
            // UIKit lives on the main thread.
            dispatch_sync(dispatch_get_main_queue(), ^{
                @autoreleasepool { done = rigPerform(request); }
            });
            reply = done;
        }
        rigSend(fd, reply);
        close(fd);
    }
}

static void rigServe(void) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return;
    struct sockaddr_in addr = {0};
    addr.sin_len = sizeof addr;
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    socklen_t len = sizeof addr;
    if (bind(fd, (struct sockaddr *)&addr, sizeof addr) != 0 || listen(fd, 8) != 0
        || getsockname(fd, (struct sockaddr *)&addr, &len) != 0) {
        NSLog(@"rig: UI control off: cannot listen on 127.0.0.1");
        close(fd);
        return;
    }
    int port = ntohs(addr.sin_port);
    NSDictionary *info = @{@"port": @(port), @"pid": @(getpid())};
    rigWriteFile(@"control.json", [NSJSONSerialization dataWithJSONObject:info options:0 error:nil]);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        for (;;) {
            int c = accept(fd, NULL, NULL);
            if (c < 0) {
                if (errno == EINTR || errno == ECONNABORTED) continue;
                break;
            }
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ rigHandle(c); });
        }
    });
}

__attribute__((constructor)) static void rigLoad(void) {
    NSDictionary *env = NSProcessInfo.processInfo.environment;
    NSString *dir = env[@"RIG_DIR"];
    if (dir.length == 0) return;
    [NSFileManager.defaultManager createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
    rigDir = [dir copy];
    BOOL frames = [env[@"RIG_FRAMES"] isEqualToString:@"1"];
    rigToken = [env[@"RIG_CONTROL_TOKEN"] copy];
    if (rigToken.length) rigEnableAccessibility();
    [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationDidFinishLaunchingNotification
                                                    object:nil
                                                     queue:NSOperationQueue.mainQueue
                                                usingBlock:^(NSNotification *n) {
        if (frames) rigStartFrames();
        if (rigToken.length) {
            rigServe();
            NSLog(@"rig: UI control on");
        }
    }];
}

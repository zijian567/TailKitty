#import <AppKit/AppKit.h>
// Private experiment. No desktop filter, TCC request, video storage, or audio.
// Output only sample timestamps, geometry and a moment of the TailKitty alpha mask.
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <libproc.h>
#import <mach/mach_time.h>
#import <signal.h>
#import <unistd.h>

static mach_timebase_info_data_t tb;
static double msPerTick, offsetMs, scale;
static NSDictionary *clockStart;
static NSMutableArray *rows;
static SCStream *capture;
static dispatch_queue_t samples;
static dispatch_source_t termSource;
static int pid, seconds;
static uint32_t windowID;
static BOOL ending, started;

static void fail(const char *msg, NSInteger code) {
    fprintf(stderr, "%s (%ld)\n", msg, (long)code);
    exit(2);
}

static void output(id obj) {
    NSData *json = [NSJSONSerialization dataWithJSONObject:obj options:0 error:nil];
    if (!json || !fwrite(json.bytes, json.length, 1, stdout)) fail("JSON output failed", 0);
    puts("");
    fflush(stdout);
}

static NSDictionary *anchor(void) {
    // Bracket the same uptime clock used by TailKitty and use the tightest pair.
    uint64_t best = UINT64_MAX, t0 = 0;
    double uptime = 0;
    for (int i=0; i<16; ++i) {
        uint64_t a = mach_absolute_time();
        double u = NSProcessInfo.processInfo.systemUptime * 1000.;
        uint64_t b = mach_absolute_time();
        if (b-a < best) { t0=a; best=b-a; uptime=u; }
    }
    double delta = uptime - ((double)t0 + 0.5*best) * msPerTick;
    return @{@"uptime_ms": @(uptime), @"mach_before": @(t0), @"mach_after": @(t0+best),
             @"span_ms": @(best*msPerTick), @"offset_ms": @(delta)};
}

static BOOL petTier(double w, double h) {
    if (fabs(w-h)>.01) return NO;
    const int tiers[] = {192,256,320,384,480,576};
    for (int i=0;i<6;i++) if (fabs(w-tiers[i])<.01) return YES;
    return NO;
}
static BOOL pawProcess(void) {
    char path[PROC_PIDPATHINFO_MAXSIZE] = {0};
    if (proc_pidpath(pid, path, sizeof(path)) <= 0) return NO;
    NSString *name = [NSString stringWithUTF8String:path].lastPathComponent;
    return [name isEqualToString:@"TailKitty"] || [name isEqualToString:@"paw-app"];
}

static BOOL rectValue(id value, CGRect *out) {
    if ([value isKindOfClass:NSDictionary.class])
        return CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)value, out);
    if ([value isKindOfClass:NSValue.class] && strcmp([value objCType],@encode(CGRect))==0) {
        [value getValue:out size:sizeof(*out)]; return YES;
    }
    return NO;
}
static NSArray *rectArray(CGRect r) {
    return @[@(r.origin.x), @(r.origin.y), @(r.size.width), @(r.size.height)];
}

typedef struct { uint64_t count, sx, sy; } Moment;
static Moment moments(const uint8_t *origin, size_t rowsize, size_t w, size_t h) {
    Moment m={0};
    for (size_t y=0; y<h; ++y) {
        const uint8_t *p=origin+rowsize*y;
        uint64_t n=0;
        for (size_t x=0; x<w; ++x) {
            uint64_t hit = p[4*x+3] >> 7;  // BGRA alpha >= 128
            n+=hit;
            m.sx+=x*hit;
        }
        m.count+=n; m.sy+=y*n;
    }
    return m;
}

static BOOL validCrop(CGRect p, size_t width, size_t height) {
    double v[]={p.origin.x,p.origin.y,p.size.width,p.size.height};
    for(int i=0;i<4;i++)
        if(!isfinite(v[i]) || v[i]<0 || fabs(round(v[i])-v[i])>.001) return NO;
    return p.size.width>0 && p.size.height>0 &&
        CGRectGetMaxX(p)<=width+.001 && CGRectGetMaxY(p)<=height+.001;
}

static void summarize(CVPixelBufferRef img, CGRect cr, double sf, double cs, NSMutableDictionary *row) {
    if(!img || CVPixelBufferGetPixelFormatType(img)!=kCVPixelFormatType_32BGRA ||
       CVPixelBufferIsPlanar(img) || sf<=0 || sf>4 || fabs(sf-scale)>.001 ||
       !isfinite(cs) || fabs(cs-1)>.001) return;
    size_t bw=CVPixelBufferGetWidth(img), bh=CVPixelBufferGetHeight(img);
    row[@"buffer_width"]=@(bw); row[@"buffer_height"]=@(bh);
    CGRect crop=CGRectApplyAffineTransform(cr,CGAffineTransformMakeScale(sf,sf));
    // macOS metadata normally expresses contentRect in points. Accept pixel
    // units only if the documented interpretation cannot fit the surface.
    BOOL pts = validCrop(crop,bw,bh);
    if (!pts) crop=cr;
    if(!validCrop(crop,bw,bh) || !petTier(crop.size.width/sf,crop.size.height/sf)) return;
    size_t x=llround(crop.origin.x), y=llround(crop.origin.y);
    size_t w=llround(crop.size.width), h=llround(crop.size.height);
    if (CVPixelBufferLockBaseAddress(img,kCVPixelBufferLock_ReadOnly)!=kCVReturnSuccess) return;
    const uint8_t *base=CVPixelBufferGetBaseAddress(img);
    size_t stride=CVPixelBufferGetBytesPerRow(img);
    BOOL ok=base && stride>=4*bw;
    Moment m={0};
    if (ok) m=moments(base + y*stride + x*4, stride, w, h);
    CVPixelBufferUnlockBaseAddress(img,kCVPixelBufferLock_ReadOnly);
    if (!ok) return;
    row[@"crop_factor"]=@(pts?sf:1.0);
    row[@"width"]=@(w); row[@"height"]=@(h);
    row[@"count"]=@(m.count); row[@"sum_x"]=@(m.sx); row[@"sum_y"]=@(m.sy);
}

static void finish(NSInteger code);
@interface Listener : NSObject<SCStreamOutput,SCStreamDelegate>
@end
static Listener *listener;
@implementation Listener
- (void)stream:(SCStream *)s didStopWithError:(NSError *)error {
    (void)s;
    dispatch_async(dispatch_get_main_queue(), ^{ finish(error.code); });
}
- (void)stream:(SCStream *)s didOutputSampleBuffer:(CMSampleBufferRef)buf ofType:(SCStreamOutputType)type {
    (void)s;
    @autoreleasepool {
        uint64_t now=mach_absolute_time();
        if (type!=SCStreamOutputTypeScreen || !CMSampleBufferIsValid(buf)) return;
        NSArray *a=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(buf,false);
        NSDictionary *info=a.firstObject;
        NSNumber *time=info[SCStreamFrameInfoDisplayTime], *status=info[SCStreamFrameInfoStatus];
        if(!status) return;
        uint64_t ticks=time.unsignedLongLongValue;
        NSMutableDictionary *r=[@{@"status":status,@"display_ticks":@(ticks),
                                  @"display_ms":@(ticks?ticks*msPerTick+offsetMs:0.0),
                                  @"callback_ms":@(now*msPerTick+offsetMs)} mutableCopy];
        CGRect sc,cr;
        if(rectValue(info[SCStreamFrameInfoScreenRect],&sc)) r[@"screen_rect"]=rectArray(sc);
        BOOL hasRect=rectValue(info[SCStreamFrameInfoContentRect],&cr);
        if(hasRect) r[@"content_rect"]=rectArray(cr);
        double sf=[info[SCStreamFrameInfoScaleFactor] doubleValue];
        double cs=[info[SCStreamFrameInfoContentScale] doubleValue];
        r[@"scale_factor"]=@(sf); r[@"content_scale"]=@(cs);
        if (status.integerValue==SCFrameStatusComplete && ticks && hasRect)
            summarize(CMSampleBufferGetImageBuffer(buf),cr,sf,cs,r);
        [rows addObject:r];
    }
}
@end

static void finish(NSInteger code) {
    if(ending) return;
    ending=YES;
    NSDictionary *end=anchor();
    dispatch_async(samples, ^{
        output(@{@"pid":@(pid),@"window_id":@(windowID),@"scale":@(scale),
                 @"numer":@(tb.numer),@"denom":@(tb.denom),@"clock_start":clockStart,
                 @"clock_end":end,@"stop_code":@(code),@"frames":rows});
        exit(rows.count?0:3);
    });
}
static void stop(void) {
    if (ending) return;
    if (!started) { finish(-1); return; }
    started=NO;
    [capture stopCaptureWithCompletionHandler:^(NSError *e) {
        dispatch_async(dispatch_get_main_queue(), ^{ finish(e.code); });
    }];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC),dispatch_get_main_queue(),^{finish(-2);});
}
static void selectPet(unsigned attempts) {
    if(!CGPreflightScreenCaptureAccess()) fail("No pre-existing permission",0);
    if(!pawProcess()) fail("Target is not TailKitty",0);
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *c,NSError *e) {
        if (!c || e) fail("Window lookup failed",e.code);
        SCWindow *match=nil;
        for (SCWindow *w in c.windows) {
            if(w.owningApplication.processID!=pid || !w.isOnScreen) continue;
            if(windowID && w.windowID!=windowID) continue;
            if(w.windowLayer!=26 || !petTier(w.frame.size.width,w.frame.size.height)) continue;
            if(match) fail("Ambiguous pet window",0);
            match=w;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if(ending) return;
            if(!match){
                if(!attempts) fail("No visible matching pet",0);
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW,100*NSEC_PER_MSEC),
                               dispatch_get_main_queue(), ^{ selectPet(attempts-1); });
                return;
            }
            windowID=match.windowID;
            if(!CGPreflightScreenCaptureAccess() || !pawProcess()) fail("Target changed",0);
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDesktopIndependentWindow:match];
            scale=filter.pointPixelScale;
            if(scale<1 || scale>4 || filter.style!=SCShareableContentStyleWindow) fail("Unexpected geometry",0);
            SCStreamConfiguration *cfg=[SCStreamConfiguration new];
            cfg.width=llround(match.frame.size.width*scale);
            cfg.height=llround(match.frame.size.height*scale);
            cfg.captureResolution=SCCaptureResolutionBest;
            cfg.scalesToFit=NO;
            cfg.preservesAspectRatio=YES;
            cfg.shouldBeOpaque=NO;
            cfg.ignoreShadowsSingleWindow=YES;
            cfg.includeChildWindows=NO;
            cfg.showsCursor=NO;
            cfg.capturesAudio=NO;
            if(@available(macOS 15,*)){
                cfg.captureMicrophone=NO;
                cfg.captureDynamicRange=SCCaptureDynamicRangeSDR;
                cfg.showMouseClicks=NO;
            }
            cfg.minimumFrameInterval=kCMTimeZero;
            cfg.pixelFormat=kCVPixelFormatType_32BGRA;
            cfg.queueDepth=3;
            listener=[Listener new];
            capture=[[SCStream alloc] initWithFilter:filter configuration:cfg delegate:listener];
            NSError *add=nil;
            if(![capture addStreamOutput:listener type:SCStreamOutputTypeScreen sampleHandlerQueue:samples error:&add])
                fail("Output rejected",add.code);
            [capture startCaptureWithCompletionHandler:^(NSError *error){
                dispatch_async(dispatch_get_main_queue(), ^{
                    if(error) fail("Start failed",error.code);
                    started=YES;
                    fprintf(stderr,"READY\n");
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)seconds*NSEC_PER_SEC),
                                   dispatch_get_main_queue(), ^{ stop(); });
                });
            }];
        });
    }];
}

static long readNumber(const char *s, long min, long max) {
    char *end=NULL;
    long n=strtol(s,&end,10);
    if(!*s || *end || n<min || n>max) fail("Invalid argument",0);
    return n;
}
int main(int argc,char **argv) {
    @autoreleasepool {
        if(mach_timebase_info(&tb)!=KERN_SUCCESS || !tb.denom || !tb.numer) fail("Clock unavailable",0);
        msPerTick = (double)tb.numer / tb.denom / 1e6;
        clockStart=anchor();
        offsetMs=[clockStart[@"offset_ms"] doubleValue];
        if(argc==2 && !strcmp(argv[1],"--preflight")) {
            BOOL granted=CGPreflightScreenCaptureAccess();
            output(@{@"preflight":@(granted),@"clock":clockStart});
            return granted?0:1;
        }
        if(argc==2 && !strcmp(argv[1],"--self-test")) {
            uint8_t data[4*24]={0};
            uint8_t *p=data+24+4;
            p[3]=127;p[7]=128;p[11]=255;p[24+3]=128;
            // Padding and out-of-crop pixels must not enter the statistics.
            data[3]=255;p[15]=255;p[24+15]=255;
            Moment m=moments(p,24,3,2);
            if(m.count!=3 || m.sx!=3 || m.sy!=1 || !validCrop(CGRectMake(1,1,3,2),5,4) ||
               validCrop(CGRectMake(3,1,3,2),5,4) || petTier(192,256) || !petTier(192,192))
                fail("Synthetic check failed",0);
            output(@{@"count":@(m.count),@"sum_x":@(m.sx),@"sum_y":@(m.sy),@"clock":clockStart});
            return 0;
        }
        if(argc!=5 || strcmp(argv[1],"--observe")) fail("Use --observe PID WINDOW_ID SECONDS, --preflight or --self-test",0);
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        pid=(int)readNumber(argv[2],1,INT_MAX);
        windowID=(uint32_t)readNumber(argv[3],0,UINT32_MAX);
        seconds=(int)readNumber(argv[4],1,120);
        samples=dispatch_queue_create("paw.timestamp",DISPATCH_QUEUE_SERIAL);
        rows=[NSMutableArray arrayWithCapacity:(seconds+1)*150];
        signal(SIGTERM,SIG_IGN);
        termSource=dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL,SIGTERM,0,dispatch_get_main_queue());
        dispatch_source_set_event_handler(termSource,^{stop();});
        dispatch_resume(termSource);
        selectPet(20);
        dispatch_main();
    }
}

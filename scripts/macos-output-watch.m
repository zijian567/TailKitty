// Read-only macOS observer. Build with
// xcrun clang -fobjc-arc -fblocks -O2 -Wall -Wextra -Werror macos-output-watch.m -framework Foundation -framework CoreAudio -framework IOKit -o output-watch
// ./output-watch 35 > events.jsonl
#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <IOKit/IOKitLib.h>
#import <signal.h>

static double nowMs(void) { return NSProcessInfo.processInfo.systemUptime * 1000.0; }
static AudioObjectPropertyAddress addr(UInt32 selector) {
    return (AudioObjectPropertyAddress){selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
}
static BOOL get(AudioObjectID id_, UInt32 selector, UInt32 *value) {
    AudioObjectPropertyAddress a = addr(selector);
    UInt32 n = sizeof(*value);
    return !AudioObjectGetPropertyData(id_, &a, 0, NULL, &n, value) && n == sizeof(*value);
}
static NSString *transport(UInt32 t) {
    switch (t) {
        case kAudioDeviceTransportTypeBuiltIn: return @"built_in";
        case kAudioDeviceTransportTypeUSB: return @"usb";
        case kAudioDeviceTransportTypeBluetooth: return @"bluetooth";
        case kAudioDeviceTransportTypeBluetoothLE: return @"bluetooth_le";
        case kAudioDeviceTransportTypeVirtual: return @"virtual";
        case kAudioDeviceTransportTypeAggregate: return @"aggregate";
        case kAudioDeviceTransportTypeHDMI: return @"hdmi";
        case kAudioDeviceTransportTypeDisplayPort: return @"displayport";
        case kAudioDeviceTransportTypeAirPlay: return @"airplay";
        case kAudioDeviceTransportTypeThunderbolt: return @"thunderbolt";
        default: return @"other";
    }
}
// Keep ephemeral object handles internal, only output aggregate transport counts.
static NSDictionary *liveOutputs(void) {
    AudioObjectPropertyAddress a = addr(kAudioHardwarePropertyDevices);
    UInt32 n = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &a, 0, NULL, &n)) return nil;
    NSMutableData *buf = [NSMutableData dataWithLength:n];
    if (n && AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, 0, NULL, &n, buf.mutableBytes)) return nil;
    const AudioDeviceID *dev = buf.bytes;
    NSMutableDictionary *result = [NSMutableDictionary dictionary];
    a = addr(kAudioDevicePropertyStreams);
    a.mScope = kAudioDevicePropertyScopeOutput;
    for (size_t i = 0; i < n / sizeof(*dev); ++i) {
        UInt32 bytes = 0, alive = 0, t = 0;
        if (AudioObjectGetPropertyDataSize(dev[i], &a, 0, NULL, &bytes)) return nil;
        if (!bytes) continue;
        if (!get(dev[i], kAudioDevicePropertyDeviceIsAlive, &alive)) return nil;
        if (!alive) continue;
        if (!get(dev[i], kAudioDevicePropertyTransportType, &t)) return nil;
        result[@(dev[i])] = transport(t);
    }
    return result;
}
static NSDictionary *counts(NSDictionary *devices, NSDictionary *excluding) {
    NSMutableDictionary *out = [NSMutableDictionary dictionary];
    for (NSNumber *key in devices) {
        NSString *kind = devices[key];
        if (![kind isEqual:excluding[key]]) out[kind] = @([out[kind] intValue] + 1);
    }
    return out;
}
// One USB Audio Class device can expose several interfaces.
static CFMutableDictionaryRef usbAudio(void) {
    CFMutableDictionaryRef match = IOServiceMatching("IOUSBHostInterface");
    if (match) CFDictionarySetValue(match, CFSTR("IOPropertyMatch"), (__bridge CFDictionaryRef)@{@"bInterfaceClass": @1});
    return match;
}
static int drain(io_iterator_t it) {
    int n = 0;
    io_object_t obj;
    while ((obj = IOIteratorNext(it))) { ++n; IOObjectRelease(obj); }
    return n;
}
static int usbCount(void) {
    io_iterator_t it = 0;
    CFMutableDictionaryRef match = usbAudio();
    if (!match || IOServiceGetMatchingServices(kIOMainPortDefault, match, &it)) return -1;
    int n = drain(it);
    IOObjectRelease(it);
    return n;
}
static NSDictionary *previous;
static NSNumber *lastDefault;
static int lastUSB = -1;
static BOOL audioEvents, usbEvents;
static void observe(NSString *source, double at, int interfaces) {
    @autoreleasepool {
        UInt32 def = 0, t = 0;
        BOOL valid = get(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice, &def);
        NSString *kind = !valid ? @"unavailable" : !def ? @"none" :
            get(def, kAudioDevicePropertyTransportType, &t) ? transport(t) : @"unknown";
        NSDictionary *devices = liveOutputs();
        int usb = usbCount();
        BOOL switched = valid && lastDefault && lastDefault.unsignedIntValue != def;
        if ([source isEqual:@"poll"] && !switched && valid && lastDefault &&
            [devices isEqual:previous] && usb == lastUSB && usb >= 0) return;
        NSMutableDictionary *row = [@{
            @"source":source, @"macos_uptime_ms":@(at), @"sample_end_ms":@(nowMs()),
            @"outputs":devices ? counts(devices, nil) : NSNull.null,
            @"default_output":kind, @"default_changed":valid && lastDefault ? @(switched) : NSNull.null,
            @"usb_audio_interfaces":usb >= 0 ? @(usb) : NSNull.null,
            @"coreaudio_listeners":@(audioEvents), @"usb_listeners":@(usbEvents)
        } mutableCopy];
        if (devices && previous) {
            row[@"appeared"] = counts(devices, previous);
            row[@"disappeared"] = counts(previous, devices);
        }
        if (interfaces) row[@"notified_interfaces"] = @(interfaces);
        if (devices) previous = devices;
        if (valid) lastDefault = @(def);
        if (usb >= 0) lastUSB = usb;
        NSData *json = [NSJSONSerialization dataWithJSONObject:row options:NSJSONWritingSortedKeys error:nil];
        fwrite(json.bytes, 1, json.length, stdout);
        puts("");
        fflush(stdout);
    }
}
static void usbCallback(void *ctx, io_iterator_t it) {
    double at = nowMs();
    int n = drain(it);
    if (n) observe(ctx ? @"usb_connected" : @"usb_disconnected", at, n);
}
static volatile sig_atomic_t stopped;
static void stop(int sig) { (void)sig; stopped = 1; }
int main(int argc, char **argv) {
    @autoreleasepool {
        char *end = NULL;
        double seconds = argc == 2 ? strtod(argv[1], &end) : 0;
        if (!isfinite(seconds) || seconds <= 0 || !end || *end) {
            fprintf(stderr, "usage: output-watch SECONDS\n"); return 2;
        }
        signal(SIGINT, stop);
        signal(SIGTERM, stop);
        dispatch_queue_t q = dispatch_get_main_queue();
        IONotificationPortRef port = IONotificationPortCreate(kIOMainPortDefault);
        io_iterator_t add = 0, rem = 0;
        if (port) {
            IONotificationPortSetDispatchQueue(port, q);
            usbEvents = !IOServiceAddMatchingNotification(port, kIOFirstMatchNotification, usbAudio(), usbCallback, &add, &add) &&
                        !IOServiceAddMatchingNotification(port, kIOTerminatedNotification, usbAudio(), usbCallback, NULL, &rem);
            if (add) drain(add);
            if (rem) drain(rem);
        }
        AudioObjectPropertyAddress list = addr(kAudioHardwarePropertyDevices), output = addr(kAudioHardwarePropertyDefaultOutputDevice);
        AudioObjectPropertyListenerBlock listener = ^(UInt32 n, const AudioObjectPropertyAddress *a) {
            double at = nowMs();
            for (UInt32 i = 0; i < n; ++i)
                observe(a[i].mSelector == kAudioHardwarePropertyDevices ? @"coreaudio_devices" : @"coreaudio_default", at, 0);
        };
        BOOL listOK = !AudioObjectAddPropertyListenerBlock(kAudioObjectSystemObject, &list, q, listener);
        BOOL outputOK = !AudioObjectAddPropertyListenerBlock(kAudioObjectSystemObject, &output, q, listener);
        audioEvents = listOK && outputOK;
        observe(@"start", nowMs(), 0);
        double until = nowMs() + seconds * 1000;
        while (!stopped && nowMs() < until) {
            @autoreleasepool {
                double next = fmin(until, nowMs() + 1000);
                [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:(next - nowMs()) / 1000.0]];
                if (!stopped && next < until) observe(@"poll", nowMs(), 0);
            }
        }
        observe(@"end", nowMs(), 0);
        if (listOK) AudioObjectRemovePropertyListenerBlock(kAudioObjectSystemObject, &list, q, listener);
        if (outputOK) AudioObjectRemovePropertyListenerBlock(kAudioObjectSystemObject, &output, q, listener);
        if (add) IOObjectRelease(add);
        if (rem) IOObjectRelease(rem);
        if (port) IONotificationPortDestroy(port);
    }
    return 0;
}

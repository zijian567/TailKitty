// Build: xcrun clang -O2 -std=c11 mouse-hid.c -framework IOKit -framework CoreFoundation -o mouse-hid
// Usage: ./mouse-hid [timeout_seconds] > motion.jsonl  (SIGINT/SIGTERM to finish early)
// No permission request, event tap, seizing, device names, coordinates or button events.
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/hid/IOHIDManager.h>
#include <IOKit/hidsystem/IOHIDLib.h>
#include <mach/mach_time.h>
#include <math.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>

static volatile sig_atomic_t finished;
static uint64_t last_tick, count;
static double ms_per_tick;

static void stop(int sig) { (void)sig; finished = 1; }

static void number(CFMutableDictionaryRef dict, CFStringRef key, int n) {
    CFNumberRef value = CFNumberCreate(NULL, kCFNumberIntType, &n);
    CFDictionarySetValue(dict, key, value);
    CFRelease(value);
}

static void restrict_inputs(IOHIDManagerRef manager) {
    CFStringRef buses[] = { CFSTR(kIOHIDTransportUSBValue),
        CFSTR(kIOHIDTransportBluetoothValue), CFSTR(kIOHIDTransportBluetoothLowEnergyValue) };
    CFMutableArrayRef rules = CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks);
    for (int i = 0; i < 3; ++i) {
        CFMutableDictionaryRef d = CFDictionaryCreateMutable(NULL, 0,
            &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        number(d, CFSTR(kIOHIDDeviceUsagePageKey), kHIDPage_GenericDesktop);
        number(d, CFSTR(kIOHIDDeviceUsageKey), kHIDUsage_GD_Mouse);
        CFDictionarySetValue(d, CFSTR(kIOHIDTransportKey), buses[i]);
        CFArrayAppendValue(rules, d);
        CFRelease(d);
    }
    IOHIDManagerSetDeviceMatchingMultiple(manager, rules);
    CFRelease(rules);

    rules = CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks);
    for (int axis = kHIDUsage_GD_X; axis <= kHIDUsage_GD_Y; ++axis) {
        CFMutableDictionaryRef d = CFDictionaryCreateMutable(NULL, 0,
            &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        number(d, CFSTR(kIOHIDElementUsagePageKey), kHIDPage_GenericDesktop);
        number(d, CFSTR(kIOHIDElementUsageKey), axis);
        CFArrayAppendValue(rules, d);
        CFRelease(d);
    }
    IOHIDManagerSetInputValueMatchingMultiple(manager, rules);
    CFRelease(rules);
}

static bool external_mouse(IOHIDDeviceRef device) {
    CFTypeRef bus = IOHIDDeviceGetProperty(device, CFSTR(kIOHIDTransportKey));
    if (!bus || !(CFEqual(bus, CFSTR(kIOHIDTransportUSBValue)) ||
        CFEqual(bus, CFSTR(kIOHIDTransportBluetoothValue)) ||
        CFEqual(bus, CFSTR(kIOHIDTransportBluetoothLowEnergyValue)))) return false;
    CFTypeRef builtin = IOHIDDeviceGetProperty(device, CFSTR(kIOHIDBuiltInKey));
    if (builtin && CFGetTypeID(builtin) == CFNumberGetTypeID()) {
        int n;
        if (!CFNumberGetValue(builtin, kCFNumberIntType, &n) || n) return false;
    } else if (builtin && !CFEqual(builtin, kCFBooleanFalse)) return false;
    return IOHIDDeviceConformsTo(device, kHIDPage_GenericDesktop, kHIDUsage_GD_Mouse) &&
        !IOHIDDeviceConformsTo(device, kHIDPage_Digitizer, kHIDUsage_Dig_TouchPad);
}

static void add_device(void *ctx, IOReturn result, void *sender, IOHIDDeviceRef device) {
    (void)sender;
    if (result == kIOReturnSuccess && external_mouse(device)) CFSetAddValue(ctx, device);
}

static void remove_device(void *ctx, IOReturn result, void *sender, IOHIDDeviceRef device) {
    (void)result; (void)sender;
    CFSetRemoveValue(ctx, device);
}

static void initial_device(const void *device, void *ctx) {
    add_device(ctx, kIOReturnSuccess, NULL, (IOHIDDeviceRef)device);
}

static bool mouse_axis(IOHIDElementRef element) {
    uint32_t axis = IOHIDElementGetUsage(element);
    if (IOHIDElementGetUsagePage(element) != kHIDPage_GenericDesktop ||
        (axis != kHIDUsage_GD_X && axis != kHIDUsage_GD_Y) ||
        !IOHIDElementIsRelative(element)) return false;
    for (IOHIDElementRef p = IOHIDElementGetParent(element); p; p = IOHIDElementGetParent(p)) {
        if (IOHIDElementGetCollectionType(p) == kIOHIDElementCollectionTypeApplication)
            return IOHIDElementGetUsagePage(p) == kHIDPage_GenericDesktop &&
                IOHIDElementGetUsage(p) == kHIDUsage_GD_Mouse;
    }
    return false;
}

static void motion(void *ctx, IOReturn result, void *sender, IOHIDValueRef value) {
    (void)sender;
    if (finished || result != kIOReturnSuccess || !value) return;
    IOHIDElementRef axis = IOHIDValueGetElement(value);
    if (!axis || !CFSetContainsValue(ctx, IOHIDElementGetDevice(axis)) ||
        !mouse_axis(axis) || IOHIDValueGetIntegerValue(value) == 0) return;
    // X and Y from one report usually share a timestamp. Ignore stale/duplicate reports.
    uint64_t tick = IOHIDValueGetTimeStamp(value);
    if (tick <= last_tick || tick > mach_absolute_time()) return;
    last_tick = tick;
    count++;
    printf("{\"type\":\"move\",\"uptime_ms\":%.6f}\n", tick * ms_per_tick);
}

static int error(const char *access, const char *reason, IOReturn code) {
    printf("{\"type\":\"error\",\"access\":\"%s\",\"reason\":\"%s\",\"code\":%d}\n",
        access, reason, (int)code);
    return 1;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    char *end = NULL;
    double seconds = argc == 2 ? strtod(argv[1], &end) : 60;
    if (argc > 2 || (end && *end) || !isfinite(seconds) || seconds <= 0 || seconds > 3600)
        return error("unchecked", "invalid_timeout", 0);
    IOHIDAccessType access = IOHIDCheckAccess(kIOHIDRequestTypeListenEvent);
    if (access != kIOHIDAccessTypeGranted)
        return error(access == kIOHIDAccessTypeDenied ? "denied" : "unknown", "preflight", 0);

    mach_timebase_info_data_t tb;
    if (mach_timebase_info(&tb) != KERN_SUCCESS || !tb.numer || !tb.denom)
        return error("granted", "mach_clock", 0);
    ms_per_tick = (double)tb.numer / tb.denom / 1e6;
    signal(SIGINT, stop);
    signal(SIGTERM, stop);
    IOHIDManagerRef manager = IOHIDManagerCreate(NULL, kIOHIDOptionsTypeNone);
    if (!manager) return error("granted", "create", 0);
    CFMutableSetRef devices = CFSetCreateMutable(NULL, 0, &kCFTypeSetCallBacks);
    restrict_inputs(manager);
    IOHIDManagerRegisterDeviceMatchingCallback(manager, add_device, devices);
    IOHIDManagerRegisterDeviceRemovalCallback(manager, remove_device, devices);
    IOHIDManagerRegisterInputValueCallback(manager, motion, devices);
    CFRunLoopRef loop = CFRunLoopGetCurrent();
    IOHIDManagerScheduleWithRunLoop(manager, loop, kCFRunLoopDefaultMode);
    IOReturn status = IOHIDManagerOpen(manager, kIOHIDOptionsTypeNone);
    int rc = 0;
    if (status != kIOReturnSuccess) {
        rc = error("granted", "open", status);
    } else {
        CFSetRef current = IOHIDManagerCopyDevices(manager);
        if (current) {
            CFSetApplyFunction(current, initial_device, devices);
            CFRelease(current);
        }
        last_tick = mach_absolute_time();
        double start = last_tick * ms_per_tick;
        printf("{\"type\":\"ready\",\"access\":\"granted\",\"uptime_ms\":%.6f,\"devices\":%ld}\n",
            start, CFSetGetCount(devices));
        while (!finished) {
            double left = seconds - (mach_absolute_time() * ms_per_tick - start) / 1000;
            if (left <= 0) break;
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, fmin(0.05, left), false);
        }
        printf("{\"type\":\"done\",\"uptime_ms\":%.6f,\"devices\":%ld,\"count\":%llu,\"status\":\"%s\"}\n",
            mach_absolute_time() * ms_per_tick, CFSetGetCount(devices), count,
            count ? "motion" : "no_physical_input");
    }
    IOHIDManagerUnscheduleFromRunLoop(manager, loop, kCFRunLoopDefaultMode);
    IOHIDManagerClose(manager, kIOHIDOptionsTypeNone);
    CFRelease(manager);
    CFRelease(devices);
    return rc;
}

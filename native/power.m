// Whether the Mac runs on its battery now, for the player to choose lighter scaling. Built by build.rs; called from
// src/mpv.rs.

#import <Foundation/Foundation.h>
#import <IOKit/ps/IOPowerSources.h>
#import <IOKit/ps/IOPSKeys.h>

int nl_on_battery(void) {
    CFTypeRef info = IOPSCopyPowerSourcesInfo();
    if (!info) return 0;
    CFStringRef source = IOPSGetProvidingPowerSourceType(info);
    int battery = source && CFStringCompare(source, CFSTR(kIOPMBatteryPowerKey), 0) == kCFCompareEqualTo;
    CFRelease(info);
    return battery;
}

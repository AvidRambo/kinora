// The Dock icon for a copy started without its app bundle (cargo run): the bundled app gets it from its .icns.
#import <Cocoa/Cocoa.h>

void nl_set_app_icon(const void *bytes, unsigned long length) {
    NSData *data = [NSData dataWithBytes:bytes length:length];
    NSImage *image = [[NSImage alloc] initWithData:data];
    if (image) [NSApp setApplicationIconImage:image];
}

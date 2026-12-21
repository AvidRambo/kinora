// The view the video is drawn in: an NSView backed by a CAOpenGLLayer that libmpv's render API draws each
// frame into (the way IINA and Nuvio draw it). GPUI shows this view inside its window as a native view and
// paints the player's controls over it. Built by build.rs; called from src/player.rs.

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#define GL_SILENCE_DEPRECATION
#import <OpenGL/OpenGL.h>
#import <OpenGL/gl3.h>
#include <dlfcn.h>
#include <mpv/client.h>
#include <mpv/render.h>
#include <mpv/render_gl.h>

static void *gl_proc_address(void *ctx, const char *name) {
    (void)ctx;
    static void *opengl = NULL;
    if (!opengl) opengl = dlopen("/System/Library/Frameworks/OpenGL.framework/OpenGL", RTLD_LAZY | RTLD_LOCAL);
    return opengl ? dlsym(opengl, name) : NULL;
}

@interface NLVideoLayer : CAOpenGLLayer
@property(nonatomic, assign) mpv_handle *mpv;
@property(nonatomic, assign) CGLPixelFormatObj pixelFormat;
@property(nonatomic, assign) mpv_render_context *renderContext;
@property(nonatomic, assign) CGLContextObj glContext;
@end

static void on_mpv_update(void *ctx) {
    NLVideoLayer *layer = (__bridge NLVideoLayer *)ctx;
    dispatch_async(dispatch_get_main_queue(), ^{
        [layer setNeedsDisplay];
    });
}

@implementation NLVideoLayer

- (instancetype)init {
    if ((self = [super init])) {
        self.asynchronous = NO;
        self.opaque = YES;
        self.needsDisplayOnBoundsChange = YES;
        self.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
        // No autoresizing of its own: it is the view's backing layer, which AppKit keeps the view's size. Resizing it
        // with its superlayer too made it grow when GPUI placed the view's clipping container, so a video smaller than
        // the window drew too tall, its top cut off and black under it.
    }
    return self;
}

static CGLPixelFormatObj choose_pixel_format(void) {
    CGLPixelFormatAttribute attributes[] = {
        kCGLPFAOpenGLProfile, (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core,
        kCGLPFAAccelerated,
        kCGLPFADoubleBuffer,
        kCGLPFAAllowOfflineRenderers,
        kCGLPFAColorSize, (CGLPixelFormatAttribute)24,
        kCGLPFAAlphaSize, (CGLPixelFormatAttribute)8,
        (CGLPixelFormatAttribute)0,
    };
    CGLPixelFormatObj format = NULL;
    GLint count = 0;
    CGLChoosePixelFormat(attributes, &format, &count);
    return format;
}

// The GL context and mpv's render context, made with the view, before anything plays: mpv's video output needs the
// render context the moment a file's video starts, and without one it turns the video off for good (the sound plays
// on over black). Made when the layer first drew, a file that opened sooner (a trailer, often) had no picture.
- (void)prepare {
    CGLPixelFormatObj format = choose_pixel_format();
    if (!format) return;
    CGLContextObj context = NULL;
    if (CGLCreateContext(format, NULL, &context) != kCGLNoError || !context) {
        CGLReleasePixelFormat(format);
        return;
    }
    self.pixelFormat = format;
    [self adoptContext:context];
}

- (void)adoptContext:(CGLContextObj)context {
    GLint swap = 1;
    CGLSetParameter(context, kCGLCPSwapInterval, &swap);
    self.glContext = context;
    if (!self.renderContext && self.mpv) {
        CGLContextObj previous = CGLGetCurrentContext();
        CGLSetCurrentContext(context);
        mpv_opengl_init_params gl = { .get_proc_address = gl_proc_address, .get_proc_address_ctx = NULL };
        int advanced = 1;
        mpv_render_param params[] = {
            { MPV_RENDER_PARAM_API_TYPE, (void *)MPV_RENDER_API_TYPE_OPENGL },
            { MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, &gl },
            { MPV_RENDER_PARAM_ADVANCED_CONTROL, &advanced },
            { 0, NULL },
        };
        mpv_render_context *render = NULL;
        if (mpv_render_context_create(&render, self.mpv, params) >= 0) {
            self.renderContext = render;
            mpv_render_context_set_update_callback(render, on_mpv_update, (__bridge void *)self);
        } else {
            NSLog(@"Kinora: mpv_render_context_create failed");
        }
        CGLSetCurrentContext(previous);
    }
}

- (CGLPixelFormatObj)copyCGLPixelFormatForDisplayMask:(uint32_t)mask {
    if (self.pixelFormat) return CGLRetainPixelFormat(self.pixelFormat);
    return choose_pixel_format();
}

// The context made in prepare (the layer releases its reference in releaseCGLContext); a new one only if that failed.
- (CGLContextObj)copyCGLContextForPixelFormat:(CGLPixelFormatObj)format {
    if (self.glContext) return CGLRetainContext(self.glContext);
    CGLContextObj context = [super copyCGLContextForPixelFormat:format];
    if (context) [self adoptContext:CGLRetainContext(context)];
    return context;
}

- (BOOL)canDrawInCGLContext:(CGLContextObj)ctx pixelFormat:(CGLPixelFormatObj)pf forLayerTime:(CFTimeInterval)t displayTime:(const CVTimeStamp *)ts {
    return YES;
}

- (void)drawInCGLContext:(CGLContextObj)ctx pixelFormat:(CGLPixelFormatObj)pf forLayerTime:(CFTimeInterval)t displayTime:(const CVTimeStamp *)ts {
    CGLSetCurrentContext(ctx);
    GLint fbo = 0;
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &fbo);
    // The layer's own size, every frame: the viewport the context comes with can keep the size the view was created
    // at (640 by 360) after the view is placed smaller, which drew the picture too big and cropped.
    CGSize size = self.bounds.size;
    int width = (int)lround(size.width * self.contentsScale);
    int height = (int)lround(size.height * self.contentsScale);
    if (width <= 0 || height <= 0) {
        GLint viewport[4] = {0, 0, 0, 0};
        glGetIntegerv(GL_VIEWPORT, viewport);
        width = viewport[2];
        height = viewport[3];
    }
    glViewport(0, 0, width, height);
    if (self.renderContext && width > 0 && height > 0) {
        // Ask mpv whether a frame is due; with advanced control the render call must be made when it is.
        (void)mpv_render_context_update(self.renderContext);
        mpv_opengl_fbo target = { .fbo = fbo, .w = width, .h = height, .internal_format = 0 };
        int flip = 1;
        int block = 0;
        mpv_render_param params[] = {
            { MPV_RENDER_PARAM_OPENGL_FBO, &target },
            { MPV_RENDER_PARAM_FLIP_Y, &flip },
            { MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &block },
            { 0, NULL },
        };
        mpv_render_context_render(self.renderContext, params);
    } else {
        glClearColor(0, 0, 0, 1);
        glClear(GL_COLOR_BUFFER_BIT);
    }
    glFlush();
    if (self.renderContext) mpv_render_context_report_swap(self.renderContext);
}

- (void)shutdown {
    if (self.renderContext) {
        if (self.glContext) CGLSetCurrentContext(self.glContext);
        mpv_render_context_set_update_callback(self.renderContext, NULL, NULL);
        mpv_render_context_free(self.renderContext);
        self.renderContext = NULL;
    }
    if (self.glContext) {
        CGLSetCurrentContext(NULL);
        CGLReleaseContext(self.glContext);
        self.glContext = NULL;
    }
    if (self.pixelFormat) {
        CGLReleasePixelFormat(self.pixelFormat);
        self.pixelFormat = NULL;
    }
    self.mpv = NULL;
}

@end

@interface NLVideoView : NSView
@property(nonatomic, strong) NLVideoLayer *videoLayer;
@end

@implementation NLVideoView

- (instancetype)initWithMpv:(mpv_handle *)mpv {
    if ((self = [super initWithFrame:NSMakeRect(0, 0, 640, 360)])) {
        NLVideoLayer *layer = [NLVideoLayer layer];
        layer.mpv = mpv;
        [layer prepare];
        self.videoLayer = layer;
        self.wantsLayer = YES;
        self.layer = layer;
        self.layerContentsRedrawPolicy = NSViewLayerContentsRedrawDuringViewResize;
    }
    return self;
}

- (BOOL)isOpaque { return YES; }
- (BOOL)acceptsFirstResponder { return NO; }

- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    self.videoLayer.contentsScale = self.window ? self.window.backingScaleFactor : 2.0;
    [self.videoLayer setNeedsDisplay];
}

- (void)viewDidMoveToWindow {
    [super viewDidMoveToWindow];
    if (self.window) {
        self.videoLayer.contentsScale = self.window.backingScaleFactor;
        [self.videoLayer setNeedsDisplay];
    }
}

@end

// Hides the pointer over the video until the mouse moves again, as players do when their controls fade.
void nl_hide_cursor_until_mouse_moves(void) {
    [NSCursor setHiddenUntilMouseMoves:YES];
}

// Returns a retained NSView (+1) for GPUI to attach.
void *nl_video_view_create(mpv_handle *mpv) {
    NLVideoView *view = [[NLVideoView alloc] initWithMpv:mpv];
    return (__bridge_retained void *)view;
}

// Frees the render context; call before mpv_terminate_destroy. Gives back the +1 from create.
void nl_video_view_shutdown(void *ptr) {
    NLVideoView *view = (__bridge_transfer NLVideoView *)ptr;
    [view.videoLayer shutdown];
    (void)view;
}

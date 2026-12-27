// unafk-capture captures the main display with ScreenCaptureKit, encodes it with
// the hardware H.264 encoder and writes Annex B to stdout. The host starts it
// once per session:  unafk-capture <width> <height> <fps> <kbps> [display id]
//
// unafk-capture audio  writes what the Mac is playing instead: 48 kHz stereo,
// signed 16-bit little-endian PCM.
//
// While it runs it takes commands on stdin, one per line:
//   keyframe     the next frame is a keyframe, and is encoded at once
//   bitrate N    the encoder aims for N kbit/s from here on
// The host sends them when the connection cannot keep up with the video.
//
// ScreenCaptureKit only delivers a frame when the screen changes. The viewer
// needs the start of the next frame to know the current one is complete, so
// when the screen goes still the last frame is encoded again (a few hundred
// bytes each) — quickly at first, then ten times a second.
#import <CoreMedia/CoreMedia.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#import <mach/mach_time.h>
#import <stdatomic.h>

static VTCompressionSessionRef enc;
static dispatch_queue_t capQ, outQ;
static atomic_int pending;       // encoded frames not yet written to stdout
static CVPixelBufferRef lastBuf; // capQ only
static uint64_t lastEncodeNs;    // capQ only
static int repeats;              // capQ only
static int gFps;
static atomic_int wantKey;       // the host asked for a keyframe

static uint64_t nowNs(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }

static void writeAll(const uint8_t *p, size_t n) {
	while (n) {
		ssize_t w = write(STDOUT_FILENO, p, n);
		if (w < 0) {
			if (errno == EINTR) continue;
			exit(0); // the host closed the pipe: session over
		}
		p += w;
		n -= (size_t)w;
	}
}

static void encoded(void *ctx, void *src, OSStatus st, VTEncodeInfoFlags flags, CMSampleBufferRef sb) {
	if (st != noErr || !sb || !CMSampleBufferDataIsReady(sb)) return;
	static const uint8_t startCode[4] = {0, 0, 0, 1};
	NSMutableData *out = [NSMutableData data];

	BOOL key = YES;
	CFArrayRef atts = CMSampleBufferGetSampleAttachmentsArray(sb, false);
	if (atts && CFArrayGetCount(atts) > 0) {
		CFDictionaryRef d = CFArrayGetValueAtIndex(atts, 0);
		if (CFDictionaryGetValue(d, kCMSampleAttachmentKey_NotSync) == kCFBooleanTrue) key = NO;
	}
	if (key) {
		CMFormatDescriptionRef fd = CMSampleBufferGetFormatDescription(sb);
		size_t count = 0;
		CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fd, 0, NULL, NULL, &count, NULL);
		for (size_t i = 0; i < count; i++) {
			const uint8_t *ps;
			size_t len;
			if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fd, i, &ps, &len, NULL, NULL) == noErr) {
				[out appendBytes:startCode length:4];
				[out appendBytes:ps length:len];
			}
		}
	}
	CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sb);
	size_t total = CMBlockBufferGetDataLength(bb);
	NSMutableData *avcc = [NSMutableData dataWithLength:total];
	if (CMBlockBufferCopyDataBytes(bb, 0, total, avcc.mutableBytes) != kCMBlockBufferNoErr) return;
	const uint8_t *p = avcc.bytes;
	size_t off = 0;
	while (off + 4 <= total) {
		uint32_t len = ((uint32_t)p[off] << 24) | ((uint32_t)p[off + 1] << 16) | ((uint32_t)p[off + 2] << 8) | p[off + 3];
		off += 4;
		if (len > total - off) break;
		[out appendBytes:startCode length:4];
		[out appendBytes:p + off length:len];
		off += len;
	}
	// An Annex B picture has no length: a viewer only knows it is complete
	// when the next start code arrives, which on a still screen can be a
	// tenth of a second later. An access unit delimiter after every picture
	// gives it that start code at once.
	static const uint8_t delimiter[6] = {0, 0, 0, 1, 0x09, 0xF0};
	[out appendBytes:delimiter length:6];
	atomic_fetch_add(&pending, 1);
	dispatch_async(outQ, ^{
		writeAll(out.bytes, out.length);
		atomic_fetch_sub(&pending, 1);
	});
}

// capQ only. When the pipe to the host is backed up (slow network), frames are
// skipped here rather than queued, so the picture stays current.
static void encodeFrame(CVPixelBufferRef pb) {
	// A keyframe that was asked for is what the viewer is waiting for: it is
	// never skipped.
	BOOL key = atomic_exchange(&wantKey, 0) != 0;
	if (!key && atomic_load(&pending) > 2) return;
	uint64_t t = nowNs();
	lastEncodeNs = t;
	NSDictionary *props = key ? @{(id)kVTEncodeFrameOptionKey_ForceKeyFrame : @YES} : nil;
	OSStatus st = VTCompressionSessionEncodeFrame(enc, pb, CMTimeMake((int64_t)(t / 1000), 1000000), kCMTimeInvalid,
		(__bridge CFDictionaryRef)props, NULL, NULL);
	if (st != noErr && key) atomic_store(&wantKey, 1);
}

static void setProp(CFStringRef key, CFTypeRef value);

// Reads the host's commands (see top of file) until stdin closes. Stdin is
// closed from the start when something other than the host runs this.
static void readCommands(void) {
	char line[64];
	while (fgets(line, sizeof line, stdin)) {
		int kbps = 0;
		if (strncmp(line, "keyframe", 8) == 0) {
			atomic_store(&wantKey, 1);
			// On a still screen the next frame could be a tenth of a second away.
			dispatch_async(capQ, ^{
				if (lastBuf && atomic_load(&wantKey)) encodeFrame(lastBuf);
			});
		} else if (sscanf(line, "bitrate %d", &kbps) == 1 && kbps >= 100 && kbps <= 500000) {
			dispatch_async(capQ, ^{
				setProp(kVTCompressionPropertyKey_AverageBitRate, (__bridge CFTypeRef)@(kbps * 1000));
			});
		}
	}
}

@interface Capturer : NSObject <SCStreamOutput, SCStreamDelegate>
@end

@implementation Capturer
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sb ofType:(SCStreamOutputType)type {
	if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sb)) return;
	NSArray *atts = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sb, false);
	NSDictionary *info = atts.firstObject;
	if ([info[SCStreamFrameInfoStatus] integerValue] != SCFrameStatusComplete) return;
	CVPixelBufferRef pb = CMSampleBufferGetImageBuffer(sb);
	if (!pb) return;
	CVPixelBufferRetain(pb);
	if (lastBuf) CVPixelBufferRelease(lastBuf);
	lastBuf = pb;
	repeats = 0;
	encodeFrame(pb);
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
	fprintf(stderr, "unafk-capture: stream stopped: %s\n", error.localizedDescription.UTF8String);
	exit(1);
}
@end

// Audio mode: system audio as interleaved 16-bit PCM on stdout.
@interface AudioTap : NSObject <SCStreamOutput, SCStreamDelegate>
@end

@implementation AudioTap
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sb ofType:(SCStreamOutputType)type {
	if (type != SCStreamOutputTypeAudio || !CMSampleBufferIsValid(sb)) return;
	const AudioStreamBasicDescription *fmt =
		CMAudioFormatDescriptionGetStreamBasicDescription(CMSampleBufferGetFormatDescription(sb));
	if (!fmt || !(fmt->mFormatFlags & kAudioFormatFlagIsFloat) || fmt->mBitsPerChannel != 32) return;
	size_t need = 0;
	CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(sb, &need, NULL, 0, NULL, NULL, 0, NULL);
	AudioBufferList *abl = malloc(need);
	CMBlockBufferRef block = NULL;
	if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(sb, NULL, abl, need, NULL, NULL,
			kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment, &block) != noErr) {
		free(abl);
		return;
	}
	BOOL planar = (fmt->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
	int chans = (int)fmt->mChannelsPerFrame;
	size_t frames = (size_t)CMSampleBufferGetNumSamples(sb);
	int16_t *out = malloc(frames * 2 * sizeof(int16_t));
	for (size_t i = 0; i < frames; i++) {
		for (int c = 0; c < 2; c++) {
			int src = c < chans ? c : 0;
			float v = planar ? ((const float *)abl->mBuffers[src].mData)[i]
			                 : ((const float *)abl->mBuffers[0].mData)[i * chans + src];
			if (v > 1) v = 1;
			if (v < -1) v = -1;
			out[i * 2 + c] = (int16_t)lrintf(v * 32767);
		}
	}
	writeAll((const uint8_t *)out, frames * 2 * sizeof(int16_t));
	free(out);
	free(abl);
	if (block) CFRelease(block);
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
	fprintf(stderr, "unafk-capture: audio stopped: %s\n", error.localizedDescription.UTF8String);
	exit(1);
}
@end

static int audioMain(void) {
	signal(SIGPIPE, SIG_IGN);
	dispatch_queue_t q = dispatch_queue_create("audio", DISPATCH_QUEUE_SERIAL);
	AudioTap *tap = [AudioTap new];
	__block SCStream *stream;
	[SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *content, NSError *err) {
		if (err || content.displays.count == 0) {
			fprintf(stderr, "unafk-capture: no screen access: %s\n", err.localizedDescription.UTF8String ?: "no displays");
			exit(3);
		}
		SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:content.displays.firstObject excludingWindows:@[]];
		SCStreamConfiguration *cfg = [SCStreamConfiguration new];
		cfg.capturesAudio = YES;
		cfg.sampleRate = 48000;
		cfg.channelCount = 2;
		// A stream always has a video side; keep it as cheap as possible.
		cfg.width = 16;
		cfg.height = 16;
		cfg.minimumFrameInterval = CMTimeMake(1, 1);
		stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:tap];
		NSError *addErr;
		if (![stream addStreamOutput:tap type:SCStreamOutputTypeAudio sampleHandlerQueue:q error:&addErr]) {
			fprintf(stderr, "unafk-capture: %s\n", addErr.localizedDescription.UTF8String);
			exit(1);
		}
		[stream startCaptureWithCompletionHandler:^(NSError *startErr) {
			if (startErr) {
				fprintf(stderr, "unafk-capture: cannot start audio: %s\n", startErr.localizedDescription.UTF8String);
				exit(3);
			}
		}];
	}];
	dispatch_main();
	return 0;
}

static void setProp(CFStringRef key, CFTypeRef value) {
	OSStatus st = VTSessionSetProperty(enc, key, value);
	if (st != noErr) fprintf(stderr, "unafk-capture: encoder property %s: %d\n",
		CFStringGetCStringPtr(key, kCFStringEncodingUTF8) ?: "?", (int)st);
}

int main(int argc, char **argv) {
	@autoreleasepool {
		if (argc == 2 && strcmp(argv[1], "audio") == 0) return audioMain();
		if (argc < 5 || argc > 7) {
			fprintf(stderr, "usage: unafk-capture <width> <height> <fps> <kbps> [display id [cursor|nocursor]]\n");
			return 2;
		}
		int w = atoi(argv[1]), h = atoi(argv[2]), kbps = atoi(argv[4]);
		CGDirectDisplayID want = argc >= 6 ? (CGDirectDisplayID)strtoul(argv[5], NULL, 10) : 0;
		BOOL showCursor = !(argc == 7 && strcmp(argv[6], "nocursor") == 0);
		if (want == 0) want = CGMainDisplayID();
		gFps = atoi(argv[3]);
		signal(SIGPIPE, SIG_IGN);
		capQ = dispatch_queue_create("capture", DISPATCH_QUEUE_SERIAL);
		outQ = dispatch_queue_create("output", DISPATCH_QUEUE_SERIAL);

		NSDictionary *spec = @{(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl : @YES};
		OSStatus st = VTCompressionSessionCreate(NULL, w, h, kCMVideoCodecType_H264,
			(__bridge CFDictionaryRef)spec, NULL, NULL, encoded, NULL, &enc);
		if (st != noErr) {
			fprintf(stderr, "unafk-capture: cannot create encoder: %d\n", (int)st);
			return 1;
		}
		setProp(kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
		setProp(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel);
		setProp(kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
		setProp(kVTCompressionPropertyKey_AverageBitRate, (__bridge CFTypeRef)@(kbps * 1000));
		setProp(kVTCompressionPropertyKey_ExpectedFrameRate, (__bridge CFTypeRef)@(gFps));
		setProp(kVTCompressionPropertyKey_MaxKeyFrameInterval, (__bridge CFTypeRef)@(gFps * 10));
		setProp(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
		setProp(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
		setProp(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
		VTCompressionSessionPrepareToEncodeFrames(enc);

		Capturer *cap = [Capturer new];
		__block SCStream *stream;
		// Windows that are not on screen are listed too: the host keeps its session
		// sign (the frame and tag shown at the Mac while someone is connected) as
		// invisible windows, and they must stay out of the picture once they appear.
		[SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:NO completionHandler:^(SCShareableContent *content, NSError *err) {
			if (err || content.displays.count == 0) {
				fprintf(stderr, "unafk-capture: no screen access: %s\n", err.localizedDescription.UTF8String ?: "no displays");
				exit(3);
			}
			SCDisplay *display = content.displays.firstObject;
			for (SCDisplay *d in content.displays)
				if (d.displayID == want) display = d;
			NSMutableArray<SCWindow *> *sign = [NSMutableArray new];
			for (SCWindow *win in content.windows)
				if ([win.title isEqualToString:@"unafk session sign"]) [sign addObject:win];
			SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:sign];
			SCStreamConfiguration *cfg = [SCStreamConfiguration new];
			cfg.width = (size_t)w;
			cfg.height = (size_t)h;
			cfg.minimumFrameInterval = CMTimeMake(1, gFps);
			cfg.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
			cfg.colorMatrix = kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
			cfg.showsCursor = showCursor;
			cfg.queueDepth = 3; // the least there is: frames that wait here are late
			stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:cap];
			NSError *addErr;
			if (![stream addStreamOutput:cap type:SCStreamOutputTypeScreen sampleHandlerQueue:capQ error:&addErr]) {
				fprintf(stderr, "unafk-capture: %s\n", addErr.localizedDescription.UTF8String);
				exit(1);
			}
			[stream startCaptureWithCompletionHandler:^(NSError *startErr) {
				if (startErr) {
					fprintf(stderr, "unafk-capture: cannot start capture: %s\n", startErr.localizedDescription.UTF8String);
					exit(3);
				}
			}];
		}];

		// Re-encode the last frame while the screen is still (see top of file).
		dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, capQ);
		uint64_t frameNs = NSEC_PER_SEC / (uint64_t)gFps;
		dispatch_source_set_timer(timer, DISPATCH_TIME_NOW, frameNs, frameNs / 4);
		dispatch_source_set_event_handler(timer, ^{
			if (!lastBuf) return;
			uint64_t idle = nowNs() - lastEncodeNs;
			uint64_t wait = repeats < 3 ? frameNs : 100 * NSEC_PER_MSEC;
			if (idle + frameNs / 4 < wait) return;
			repeats++;
			encodeFrame(lastBuf);
		});
		dispatch_resume(timer);
		[NSThread detachNewThreadWithBlock:^{ readCommands(); }];
		dispatch_main();
	}
}

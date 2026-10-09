#import <AVFAudio/AVFAudio.h>
#import <AudioToolbox/AudioToolbox.h>

// Compiled into the iOS app target. PCM stays in the Rust audio worker's bounded rings.
typedef void (*YappersCapture)(const void *, const int16_t *, uint32_t);
typedef void (*YappersPlayback)(const void *, int16_t *, uint32_t);
typedef void (*YappersFault)(const void *);

@interface YappersVoiceIO : NSObject {
@public
    AudioUnit unit;
    const void *context;
    YappersCapture capture;
    YappersPlayback playback;
    YappersFault fault;
    int16_t input[4096];
    BOOL wantsSpeaker;
    BOOL started;
}
@end

@implementation YappersVoiceIO
- (void)interrupted:(NSNotification *)notification {
    NSNumber *kind = notification.userInfo[AVAudioSessionInterruptionTypeKey];
    if (kind.unsignedIntegerValue == AVAudioSessionInterruptionTypeBegan && fault) fault(context);
}
- (void)routeChanged:(NSNotification *)notification {
    // Reapply the preference after accessory removal; an attached headset wins.
    [self applyRoute];
}
- (BOOL)hasHeadset {
    for (AVAudioSessionPortDescription *port in AVAudioSession.sharedInstance.availableInputs) {
        NSString *type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadsetMic] ||
            [type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return YES;
    }
    for (AVAudioSessionPortDescription *port in AVAudioSession.sharedInstance.currentRoute.outputs) {
        NSString *type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadphones] ||
            [type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortBluetoothA2DP] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return YES;
    }
    return NO;
}
- (BOOL)applyRoute {
    AVAudioSession *session = AVAudioSession.sharedInstance;
    AVAudioSessionCategoryOptions options = AVAudioSessionCategoryOptionAllowBluetoothHFP;
    if (wantsSpeaker && ![self hasHeadset]) options |= AVAudioSessionCategoryOptionDefaultToSpeaker;
    if ([session.category isEqualToString:AVAudioSessionCategoryPlayAndRecord] &&
        [session.mode isEqualToString:AVAudioSessionModeVoiceChat] &&
        session.categoryOptions == options) return YES;
    NSError *error = nil;
    [session setCategory:AVAudioSessionCategoryPlayAndRecord mode:AVAudioSessionModeVoiceChat options:options error:&error];
    return error == nil;
}
@end

static OSStatus captureInput(void *ref, AudioUnitRenderActionFlags *flags,
                             const AudioTimeStamp *time, UInt32 bus, UInt32 frames,
                             AudioBufferList *unused) {
    (void)bus; (void)unused;
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)ref;
    if (frames > 4096) { if (io->fault) io->fault(io->context); return kAudio_ParamError; }
    AudioBufferList list = { .mNumberBuffers = 1,
        .mBuffers = {{ .mNumberChannels = 1, .mDataByteSize = frames * sizeof(int16_t), .mData = io->input }} };
    OSStatus status = AudioUnitRender(io->unit, flags, time, 1, frames, &list);
    if (status == noErr && io->capture) io->capture(io->context, io->input, frames);
    else if (status != noErr && io->fault) io->fault(io->context);
    return status;
}

static OSStatus renderOutput(void *ref, AudioUnitRenderActionFlags *flags,
                             const AudioTimeStamp *time, UInt32 bus, UInt32 frames,
                             AudioBufferList *list) {
    (void)flags; (void)time; (void)bus;
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)ref;
    if (list->mNumberBuffers < 1 || !list->mBuffers[0].mData) return kAudio_ParamError;
    if (io->playback) io->playback(io->context, list->mBuffers[0].mData, frames);
    else memset(list->mBuffers[0].mData, 0, list->mBuffers[0].mDataByteSize);
    return noErr;
}

// Returns 0 on success, 2 for denied microphone permission, 1 for device failure.
int32_t yappers_voice_open(bool speaker, const void *context, YappersCapture capture,
                           YappersPlayback playback, YappersFault fault, void **result) {
    *result = NULL;
    AVAudioSession *session = AVAudioSession.sharedInstance;
    if (session.recordPermission == AVAudioSessionRecordPermissionUndetermined) {
        dispatch_semaphore_t signal = dispatch_semaphore_create(0);
        [session requestRecordPermission:^(BOOL granted) { (void)granted; dispatch_semaphore_signal(signal); }];
        dispatch_semaphore_wait(signal, dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC));
    }
    if (session.recordPermission != AVAudioSessionRecordPermissionGranted) return 2;
    YappersVoiceIO *io = [YappersVoiceIO new];
    io->context = context; io->capture = capture; io->playback = playback; io->fault = fault;
    io->wantsSpeaker = speaker;
    if (![io applyRoute]) return 1;
    NSError *error = nil;
    [session setPreferredSampleRate:48000 error:&error];
    [session setPreferredIOBufferDuration:0.02 error:&error];
    if (![session setActive:YES error:&error]) return 1;
    AudioComponentDescription desc = { .componentType = kAudioUnitType_Output,
        .componentSubType = kAudioUnitSubType_VoiceProcessingIO,
        .componentManufacturer = kAudioUnitManufacturer_Apple };
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component || AudioComponentInstanceNew(component, &io->unit) != noErr) goto failed;
    UInt32 enabled = 1;
    if (AudioUnitSetProperty(io->unit, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1,
                             &enabled, sizeof(enabled)) != noErr) goto failed;
    AudioStreamBasicDescription format = { .mSampleRate = 48000,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = 2, .mFramesPerPacket = 1, .mBytesPerFrame = 2,
        .mChannelsPerFrame = 1, .mBitsPerChannel = 16 };
    if (AudioUnitSetProperty(io->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1,
                             &format, sizeof(format)) != noErr ||
        AudioUnitSetProperty(io->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0,
                             &format, sizeof(format)) != noErr) goto failed;
    AURenderCallbackStruct input = { .inputProc = captureInput, .inputProcRefCon = (__bridge void *)io };
    AURenderCallbackStruct output = { .inputProc = renderOutput, .inputProcRefCon = (__bridge void *)io };
    if (AudioUnitSetProperty(io->unit, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 1,
                             &input, sizeof(input)) != noErr ||
        AudioUnitSetProperty(io->unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0,
                             &output, sizeof(output)) != noErr ||
        AudioUnitInitialize(io->unit) != noErr) goto failed;
    [NSNotificationCenter.defaultCenter addObserver:io selector:@selector(interrupted:) name:AVAudioSessionInterruptionNotification object:session];
    [NSNotificationCenter.defaultCenter addObserver:io selector:@selector(routeChanged:) name:AVAudioSessionRouteChangeNotification object:session];
    *result = (__bridge_retained void *)io;
    return 0;
failed:
    if (io->unit) AudioComponentInstanceDispose(io->unit);
    [session setActive:NO error:nil];
    return 1;
}

int32_t yappers_voice_start(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    if (io->started) return 0;
    OSStatus status = AudioOutputUnitStart(io->unit);
    if (status == noErr) io->started = YES;
    return status == noErr ? 0 : 1;
}
int32_t yappers_voice_pause(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    if (!io->started) return 0;
    OSStatus status = AudioOutputUnitStop(io->unit);
    if (status == noErr) io->started = NO;
    return status == noErr ? 0 : 1;
}
void yappers_voice_close(void *handle) {
    YappersVoiceIO *io = (__bridge_transfer YappersVoiceIO *)handle;
    [NSNotificationCenter.defaultCenter removeObserver:io];
    if (io->started) AudioOutputUnitStop(io->unit);
    AudioUnitUninitialize(io->unit);
    AudioComponentInstanceDispose(io->unit);
    [AVAudioSession.sharedInstance setActive:NO error:nil];
}
int32_t yappers_voice_set_speaker(void *handle, bool speaker) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    io->wantsSpeaker = speaker;
    return [io applyRoute] ? 0 : 1;
}
int32_t yappers_voice_route(void *handle) {
    (void)handle;
    for (AVAudioSessionPortDescription *port in AVAudioSession.sharedInstance.currentRoute.outputs) {
        NSString *type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortBuiltInSpeaker]) return 2;
        if ([type isEqualToString:AVAudioSessionPortBuiltInReceiver]) return 1;
        if ([type isEqualToString:AVAudioSessionPortHeadphones] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return 3;
        if ([type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortBluetoothA2DP]) return 4;
    }
    return 0;
}

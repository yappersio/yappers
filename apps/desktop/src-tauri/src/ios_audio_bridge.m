#import <AVFAudio/AVFAudio.h>
#import <AudioToolbox/AudioToolbox.h>
#import <UIKit/UIKit.h>
#include <stdatomic.h>
#include <stdint.h>

static atomic_bool callKitActive = false;
static NSString *const callKitAudioChanged = @"YappersCallKitAudioChanged";
void yappers_callkit_audio_active(bool active) {
    atomic_store(&callKitActive, active);
    [NSNotificationCenter.defaultCenter postNotificationName:callKitAudioChanged object:nil];
}

// Compiled into the iOS app target. PCM stays in the Rust audio worker's bounded rings.
typedef void (*YappersCapture)(const void *, const int16_t *, uint32_t);
typedef void (*YappersPlayback)(const void *, int16_t *, uint32_t);
typedef void (*YappersFault)(const void *);

static UIApplicationState appState(void) {
    if (NSThread.isMainThread) return UIApplication.sharedApplication.applicationState;
    __block UIApplicationState state;
    dispatch_sync(dispatch_get_main_queue(), ^{ state = UIApplication.sharedApplication.applicationState; });
    return state;
}

@interface YappersVoiceIO : NSObject {
@public
    AudioUnit unit;
    const void *context;
    YappersCapture capture;
    YappersPlayback playback;
    YappersFault fault;
    int16_t input[4096];
    BOOL wantsSpeaker;
    atomic_bool started;
    BOOL sessionActive;
    BOOL interrupted;
    BOOL resumeAfterInterruption;
    BOOL closed;
    BOOL callKitManaged;
    atomic_uint_fast64_t interruptionsSeen;
    atomic_uint_fast64_t routeChangesSeen;
}
@end

@implementation YappersVoiceIO
- (void)resumeOrFault {
    resumeAfterInterruption = NO;
    NSError *error = nil;
    AVAudioSession *session = AVAudioSession.sharedInstance;
    if (callKitManaged && !atomic_load(&callKitActive)) return;
    if (!callKitManaged && ![session setActive:YES error:&error]) { if (fault) fault(context); return; }
    sessionActive = YES;
    if (![self applyRoute] || AudioOutputUnitStart(unit) != noErr) {
        if (fault) fault(context);
        return;
    }
    started = YES;
}
- (void)interrupted:(NSNotification *)notification {
    NSNumber *kind = notification.userInfo[AVAudioSessionInterruptionTypeKey];
    if (kind.unsignedIntegerValue == AVAudioSessionInterruptionTypeBegan) {
        atomic_fetch_add(&interruptionsSeen, 1);
    }
    UIApplicationState state = kind.unsignedIntegerValue == AVAudioSessionInterruptionTypeEnded
        ? appState() : UIApplicationStateInactive;
    @synchronized (self) {
        if (closed) return;
        if (kind.unsignedIntegerValue == AVAudioSessionInterruptionTypeBegan) {
            if (interrupted) return;
            interrupted = YES;
            sessionActive = NO;
            resumeAfterInterruption = started;
            if (started) AudioOutputUnitStop(unit);
            started = NO;
        } else if (kind.unsignedIntegerValue == AVAudioSessionInterruptionTypeEnded) {
            if (!interrupted) return;
            interrupted = NO;
            if (!resumeAfterInterruption) return;
            if (state == UIApplicationStateActive || (callKitManaged && atomic_load(&callKitActive))) [self resumeOrFault];
            else if (state == UIApplicationStateBackground) {
                resumeAfterInterruption = NO;
                if (fault) fault(context);
            } else {
                // The foreground notification may have arrived before this ended notification.
                dispatch_async(dispatch_get_main_queue(), ^{ [self becameActive:nil]; });
            }
        }
    }
}
- (void)becameActive:(NSNotification *)notification {
    (void)notification;
    if (appState() != UIApplicationStateActive) return;
    @synchronized (self) {
        if (!closed && !interrupted && resumeAfterInterruption && !started) [self resumeOrFault];
    }
}
- (void)enteredBackground:(NSNotification *)notification {
    (void)notification;
    @synchronized (self) {
        if (!closed && !interrupted && resumeAfterInterruption && !callKitManaged) {
            resumeAfterInterruption = NO;
            if (fault) fault(context);
        }
    }
}
- (void)callKitChanged:(NSNotification *)notification {
    (void)notification;
    @synchronized (self) {
        if (closed || !callKitManaged) return;
        if (!atomic_load(&callKitActive)) {
            resumeAfterInterruption = resumeAfterInterruption || started;
            if (started) AudioOutputUnitStop(unit);
            started = NO; sessionActive = NO;
        } else if (!interrupted && resumeAfterInterruption && !started) { [self resumeOrFault]; }
    }
}
- (void)routeChanged:(NSNotification *)notification {
    atomic_fetch_add(&routeChangesSeen, 1);
    NSNumber *reason = notification.userInfo[AVAudioSessionRouteChangeReasonKey];
    if (reason.unsignedIntegerValue == AVAudioSessionRouteChangeReasonOverride) return;
    @synchronized (self) {
        if (!closed && !interrupted) [self applyRoute];
    }
}
- (AVAudioSessionPortDescription *)headsetInput {
    AVAudioSession *session = AVAudioSession.sharedInstance;
    for (AVAudioSessionPortDescription *port in session.currentRoute.inputs) {
        NSString *type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadsetMic] ||
            [type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return port;
    }
    for (AVAudioSessionPortDescription *port in session.availableInputs) {
        NSString *type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadsetMic] ||
            [type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return port;
    }
    return nil;
}
- (BOOL)hasHeadset {
    if ([self headsetInput]) return YES;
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
    NSError *error = nil;
    if (![session.category isEqualToString:AVAudioSessionCategoryPlayAndRecord] ||
        ![session.mode isEqualToString:AVAudioSessionModeVoiceChat] ||
        session.categoryOptions != options) {
        if (![session setCategory:AVAudioSessionCategoryPlayAndRecord mode:AVAudioSessionModeVoiceChat
                           options:options error:&error]) return NO;
    }
    if (!sessionActive) return YES;
    AVAudioSessionPortDescription *headset = [self headsetInput];
    AVAudioSessionPortDescription *preferred = session.preferredInput;
    if (headset) {
        // Selecting an HFP input also selects its output. Avoid another route notification
        // when the preferred port is already the one we requested.
        if (![preferred.UID isEqualToString:headset.UID] &&
            ![session setPreferredInput:headset error:&error]) return NO;
    } else if (preferred && ![session setPreferredInput:nil error:&error]) {
        return NO;
    }
    AVAudioSessionPortOverride output = wantsSpeaker && ![self hasHeadset]
        ? AVAudioSessionPortOverrideSpeaker : AVAudioSessionPortOverrideNone;
    return [session overrideOutputAudioPort:output error:&error];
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
int32_t yappers_voice_open(bool speaker, bool directCall, const void *context, YappersCapture capture,
                           YappersPlayback playback, YappersFault fault, void **result) {
    *result = NULL;
    BOOL managed = directCall && atomic_load(&callKitActive);
    if (appState() == UIApplicationStateBackground && !managed) return 1;
    AVAudioSession *session = AVAudioSession.sharedInstance;
    AVAudioSessionRecordPermission permission = session.recordPermission;
    if (permission == AVAudioSessionRecordPermissionUndetermined) {
        if (appState() == UIApplicationStateBackground) return 2;
        dispatch_semaphore_t signal = dispatch_semaphore_create(0);
        __block BOOL granted = NO;
        [session requestRecordPermission:^(BOOL allowed) { granted = allowed; dispatch_semaphore_signal(signal); }];
        dispatch_semaphore_wait(signal, DISPATCH_TIME_FOREVER);
        if (!granted) return 2;
    } else if (permission != AVAudioSessionRecordPermissionGranted) {
        return 2;
    }
    if (appState() == UIApplicationStateBackground && !(managed && atomic_load(&callKitActive))) return 1;
    YappersVoiceIO *io = [YappersVoiceIO new];
    io->context = context; io->capture = capture; io->playback = playback; io->fault = fault;
    io->wantsSpeaker = speaker;
    io->callKitManaged = managed;
    atomic_init(&io->interruptionsSeen, 0);
    atomic_init(&io->routeChangesSeen, 0);
    if (![io applyRoute]) return 1;
    NSError *error = nil;
    [session setPreferredSampleRate:48000 error:&error];
    [session setPreferredIOBufferDuration:0.02 error:&error];
    if (!managed && ![session setActive:YES error:&error]) return 1;
    io->sessionActive = YES;
    if (![io applyRoute]) goto failed;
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
    [NSNotificationCenter.defaultCenter addObserver:io selector:@selector(becameActive:) name:UIApplicationDidBecomeActiveNotification object:nil];
    [NSNotificationCenter.defaultCenter addObserver:io selector:@selector(enteredBackground:) name:UIApplicationDidEnterBackgroundNotification object:nil];
    [NSNotificationCenter.defaultCenter addObserver:io selector:@selector(callKitChanged:) name:callKitAudioChanged object:nil];
    *result = (__bridge_retained void *)io;
    return 0;
failed:
    if (io->unit) AudioComponentInstanceDispose(io->unit);
    if (!managed) [session setActive:NO error:nil];
    return 1;
}

int32_t yappers_voice_start(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    UIApplicationState state = appState();
    @synchronized (io) {
        if (io->closed) return 1;
        if (io->interrupted) { io->resumeAfterInterruption = YES; return 0; }
        if (io->started) return 0;
        if (state == UIApplicationStateBackground && !(io->callKitManaged && atomic_load(&callKitActive))) return 1;
        if (!io->sessionActive) {
            NSError *error = nil;
            if (io->callKitManaged && !atomic_load(&callKitActive)) return 1;
            if (!io->callKitManaged && ![AVAudioSession.sharedInstance setActive:YES error:&error]) return 1;
            io->sessionActive = YES;
            if (![io applyRoute]) return 1;
        }
        OSStatus status = AudioOutputUnitStart(io->unit);
        if (status == noErr) io->started = YES;
        return status == noErr ? 0 : 1;
    }
}
int32_t yappers_voice_pause(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    @synchronized (io) {
        if (io->closed) return 1;
        io->resumeAfterInterruption = NO;
        if (io->started && AudioOutputUnitStop(io->unit) != noErr) return 1;
        io->started = NO;
        if (io->sessionActive && !io->interrupted) {
            NSError *error = nil;
            if (!io->callKitManaged && ![AVAudioSession.sharedInstance setActive:NO error:&error]) return 1;
            io->sessionActive = NO;
        }
        return 0;
    }
}
void yappers_voice_close(void *handle) {
    YappersVoiceIO *io = (__bridge_transfer YappersVoiceIO *)handle;
    @synchronized (io) {
        io->closed = YES;
        io->resumeAfterInterruption = NO;
        [NSNotificationCenter.defaultCenter removeObserver:io];
        if (io->started) AudioOutputUnitStop(io->unit);
        io->started = NO;
        AudioUnitUninitialize(io->unit);
        AudioComponentInstanceDispose(io->unit);
        io->unit = NULL;
        if (!io->callKitManaged) [AVAudioSession.sharedInstance setActive:NO error:nil];
        io->sessionActive = NO;
        // A completed voice call must not leave later UI cues on the receiver/voiceChat route.
        NSError *error = nil;
        if (!atomic_load(&callKitActive) && ![AVAudioSession.sharedInstance setCategory:AVAudioSessionCategoryAmbient
                mode:AVAudioSessionModeDefault options:0 error:&error]) {
            NSLog(@"Yappers could not restore the ambient audio session: %@", error.localizedDescription);
        }
    }
}
int32_t yappers_voice_set_speaker(void *handle, bool speaker) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    @synchronized (io) {
        if (io->closed) return 1;
        BOOL previous = io->wantsSpeaker;
        io->wantsSpeaker = speaker;
        if (io->interrupted) return 0;
        BOOL applied = [io applyRoute];
        if (!applied) io->wantsSpeaker = previous;
        return applied ? 0 : 1;
    }
}
bool yappers_voice_running(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    return atomic_load(&io->started);
}
void yappers_voice_stats(void *handle, uint64_t *interruptions, uint64_t *routeChanges) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    if (interruptions) *interruptions = io ? (uint64_t)atomic_load(&io->interruptionsSeen) : 0;
    if (routeChanges) *routeChanges = io ? (uint64_t)atomic_load(&io->routeChangesSeen) : 0;
}
int32_t yappers_voice_route(void *handle) {
    YappersVoiceIO *io = (__bridge YappersVoiceIO *)handle;
    @synchronized (io) {
        if (io->closed) return 0;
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
}

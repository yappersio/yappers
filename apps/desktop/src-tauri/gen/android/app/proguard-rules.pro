# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile

# Native registration and argument decoding use reflection; no JS API is exported.
-keep class io.yappers.app.AndroidVaultPlugin { public <init>(android.app.Activity); @app.tauri.annotation.Command public *; }
-keep class io.yappers.app.VaultAliasArgs { *; }
-keep class io.yappers.app.VaultWrapArgs { *; }
-keep class io.yappers.app.VaultUnwrapArgs { *; }

# Registered by class name; permission callbacks and native JNI names are reflective.
-keep class io.yappers.app.AndroidAudioPlugin {
  public <init>(android.app.Activity);
  @app.tauri.annotation.Command public *;
  @app.tauri.annotation.PermissionCallback *;
  native <methods>;
}

# Rust exports this callback by its fully qualified JNI name. The argument
# passed back into Java is the erased java.util.function.Predicate.
-keep class io.yappers.app.AndroidNotificationEngine {
  private native boolean nativeDisplayWarmNotice(java.lang.String, java.lang.String, java.util.function.Predicate);
}

# Instrumentation runner references this existing transitive class in the target APK.
-keep class androidx.tracing.Trace { *; }

# Voice argument DTOs are decoded reflectively, and JNI names must survive R8.
-keep class io.yappers.app.AudioAcquireArgs { *; }
-keep class io.yappers.app.AudioStreamArgs { *; }
-keep class io.yappers.app.AudioRouteArgs { *; }
-keep class io.yappers.app.AudioMutedArgs { *; }
-keep class io.yappers.app.AndroidVoiceEngine { *; }

# The mini app view host: registered by class name, arguments decoded reflectively, and the JNI
# names Rust exports (`webxdc/runner/mobile/android.rs`) must survive R8.
-keep class io.yappers.app.WebxdcRunnerPlugin { public <init>(android.app.Activity); @app.tauri.annotation.Command public *; }
-keep class io.yappers.app.WebxdcOpenArgs { *; }
-keep class io.yappers.app.WebxdcViewArgs { *; }
-keep class io.yappers.app.WebxdcEvaluateArgs { *; }
-keep class io.yappers.app.WebxdcVisibleArgs { *; }
-keep class io.yappers.app.WebxdcBoundsArgs { *; }
-keep class io.yappers.app.WebxdcNative { native <methods>; }

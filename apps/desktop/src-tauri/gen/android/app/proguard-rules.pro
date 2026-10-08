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
-keep class computer.iroh.hub.AndroidVaultPlugin { public <init>(android.app.Activity); @app.tauri.annotation.Command public *; }
-keep class computer.iroh.hub.VaultAliasArgs { *; }
-keep class computer.iroh.hub.VaultWrapArgs { *; }
-keep class computer.iroh.hub.VaultUnwrapArgs { *; }

# Registered by class name; permission callbacks and native JNI names are reflective.
-keep class computer.iroh.hub.AndroidAudioPlugin {
  public <init>(android.app.Activity);
  @app.tauri.annotation.Command public *;
  @app.tauri.annotation.PermissionCallback *;
  native <methods>;
}

# Instrumentation runner references this existing transitive class in the target APK.
-keep class androidx.tracing.Trace { *; }

# Voice argument DTOs are decoded reflectively, and JNI names must survive R8.
-keep class computer.iroh.hub.AudioAcquireArgs { *; }
-keep class computer.iroh.hub.AudioStreamArgs { *; }
-keep class computer.iroh.hub.AudioRouteArgs { *; }
-keep class computer.iroh.hub.AudioMutedArgs { *; }
-keep class computer.iroh.hub.AndroidVoiceEngine { *; }

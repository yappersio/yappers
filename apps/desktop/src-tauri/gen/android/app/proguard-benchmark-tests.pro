# The separate instrumentation APK calls Kotlin runtime helpers in the
# minified target. Retain their original class/member names only for the
# explicit benchmark/testing release; normal release optimization is unchanged.
-keep class kotlin.jvm.internal.Intrinsics { *; }

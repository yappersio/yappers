# The separate instrumentation APK calls Kotlin runtime helpers in the
# minified target. Retain their original class/member names only for the
# explicit benchmark/testing release; normal release optimization is unchanged.
-keep class kotlin.jvm.internal.Intrinsics { *; }
-keep class kotlin.Unit { *; }
# The separate test APK calls these directly, while production reaches the
# engine through AndroidVaultPlugin. Keep the test-facing API in this variant.
-keep class computer.iroh.hub.AndroidKeystoreEngine { *; }
-keep class computer.iroh.hub.WrappedDek { *; }

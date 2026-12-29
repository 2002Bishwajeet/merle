# UniFFI's bindings reach the Rust library through JNA, which finds classes and fields by name.
-dontwarn java.awt.*
-keep class com.sun.jna.** { *; }
-keep class email.merle.core.** { *; }

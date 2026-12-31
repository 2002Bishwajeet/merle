plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

/** The phone's processor. CI's emulator has another (scripts/mobile-android.sh). */
val processor = providers.gradleProperty("abi").getOrElse("arm64-v8a")

android {
    namespace = "email.merle.android"
    compileSdk {
        version = release(37) { minorApiLevel = 1 }
    }
    // Without it Gradle packages the Rust library with its symbol table, 1 MB of the download.
    ndkVersion = "27.1.12297006"

    defaultConfig {
        applicationId = "email.merle.android"
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk { abiFilters += processor }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    // The etchings of the empty mailboxes are the desktop app's own files.
    sourceSets["main"].assets.directories.add("../../../crates/app/assets/quiet")

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

/** Builds the Rust library and its Kotlin bindings with mobile/build-android.sh. Cargo decides what is stale. */
abstract class BuildRust @Inject constructor(private val processes: ExecOperations) : DefaultTask() {
    @get:Internal abstract val script: RegularFileProperty
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val abi: Property<String>
    @get:OutputDirectory abstract val libraries: DirectoryProperty
    @get:OutputDirectory abstract val bindings: DirectoryProperty

    init {
        outputs.upToDateWhen { false }
    }

    @TaskAction
    fun build() {
        processes.exec { commandLine(script.get().asFile.path, profile.get(), libraries.get().asFile.path, bindings.get().asFile.path, abi.get()) }
    }
}

androidComponents {
    onVariants { variant ->
        val name = variant.name.replaceFirstChar(Char::uppercase)
        val rust = tasks.register<BuildRust>("buildRust$name") {
            script = layout.projectDirectory.file("../../build-android.sh")
            profile = variant.buildType
            abi = processor
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(rust, BuildRust::libraries)
        variant.sources.kotlin?.addGeneratedSourceDirectory(rust, BuildRust::bindings)
    }
}

composeCompiler {
    stabilityConfigurationFiles.add(layout.projectDirectory.file("stability.conf"))
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.activity.compose)
    implementation(libs.compose.material3)
    implementation(libs.coroutines.android)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.navigation.compose)
    implementation(libs.serialization.core)
    implementation(libs.work.runtime)
    implementation(libs.jna) { artifact { type = "aar" } }

    debugImplementation(libs.compose.ui.test.manifest)
    androidTestImplementation(platform(libs.compose.bom))
    androidTestImplementation(libs.compose.ui.test.junit4)
    androidTestImplementation(libs.test.junit)
    androidTestImplementation(libs.test.runner)
}

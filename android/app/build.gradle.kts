plugins {
  alias(libs.plugins.android)
  alias(libs.plugins.compose)
  alias(libs.plugins.roborazzi)
  alias(libs.plugins.wire)
}

android {
  namespace = "gg.strims.app"
  compileSdk { version = release(37) { minorApiLevel = 2 } }
  defaultConfig {
    applicationId = "gg.strims.app"
    minSdk = 26
    targetSdk = 36
    versionCode = 1
    versionName = "0.1"
  }
  buildFeatures {
    buildConfig = true
    compose = true
  }
  // The stories' emotes, those of the web's.
  sourceSets.getByName("debug").assets.srcDir("../../src/devtools/mocks/chat/emotes")
  testOptions.unitTests.isIncludeAndroidResources = true
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
}

wire {
  sourcePath { srcDir("../../schema") }
  // The RPC envelope.
  sourcePath {
    srcDir("../../crates/strims-proto/proto")
    include("rpc/rpc.proto")
  }
  kotlin { rpcRole = "none" }
}

dependencies {
  implementation(platform(libs.compose.bom))
  implementation(libs.compose.foundation)
  implementation(libs.activity.compose)
  implementation(libs.coil)
  implementation(libs.coil.okhttp)
  implementation(libs.coroutines)
  implementation(libs.media3.exoplayer)
  implementation(libs.media3.hls)
  implementation(libs.media3.okhttp)
  implementation(libs.media3.ui)
  implementation(libs.okhttp)
  implementation(libs.wire.runtime)
  implementation(libs.zxing)
  testImplementation(platform(libs.compose.bom))
  testImplementation(libs.compose.ui.test)
  testImplementation(libs.junit)
  testImplementation(libs.robolectric)
  testImplementation(libs.roborazzi)
}

// The stories' baselines. recordRoborazziDebug writes them, verifyRoborazziDebug
// fails where a story has changed, and compareRoborazziDebug only shows it.
roborazzi { outputDir = file("src/test/screenshots") }

// The strims-svc binary the RPC tests run; without it they are skipped.
tasks.withType<Test>().configureEach {
  val svc = providers.environmentVariable("STRIMS_SVC")
  inputs.property("svc", svc).optional(true)
}

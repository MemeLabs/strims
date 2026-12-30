import com.android.build.api.variant.BuildConfigField
import groovy.json.JsonParserType
import groovy.json.JsonSlurper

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
  sourceSets.getByName("debug").assets.srcDir("../../../src/devtools/mocks/chat/emotes")
  // Without the libraries' other languages, which would win over a user's second choice.
  androidResources.localeFilters += file("../../../assets/locales").list().orEmpty()
  testOptions.unitTests.isIncludeAndroidResources = true
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
}

/**
 * Makes string resources of the web UI's translations: `player.fullScreen` is
 * R.string.player_fullScreen. A message's ICU syntax is kept, for tr() to format.
 * locales_config lists the languages, for the system's settings.
 */
abstract class GenerateStrings : DefaultTask() {
  @get:InputDirectory
  @get:PathSensitive(PathSensitivity.RELATIVE)
  abstract val locales: DirectoryProperty

  @get:OutputDirectory abstract val resources: DirectoryProperty

  @TaskAction
  fun generate() {
    val out = resources.get().asFile
    out.deleteRecursively()
    val languages = locales.get().asFile.listFiles().orEmpty().sorted()
    for (dir in languages) {
      val language = dir.name
      // Lax, for the comments.
      val messages = JsonSlurper().setType(JsonParserType.LAX).parse(dir.resolve("translation.json"), "UTF-8")
      val strings = sortedMapOf<String, String>()
      flatten("", messages) { key, text ->
        val name = key.replace('.', '_')
        check(Regex("[A-Za-z][A-Za-z0-9_]*").matches(name)) { "$language: $key can't name a resource" }
        check(strings.put(name, text) == null) { "$language: two keys are named $name" }
      }
      val file = out.resolve(if (language == DEFAULT) "values/strings.xml" else "values-$language/strings.xml")
      file.parentFile.mkdirs()
      file.writeText(
        strings.entries.joinToString("\n", "<resources>\n", "\n</resources>\n") { (name, text) ->
          "  <string name=\"$name\" formatted=\"false\">\"${escape(text)}\"</string>"
        }
      )
    }
    val config = out.resolve("xml/locales_config.xml")
    config.parentFile.mkdirs()
    config.writeText(
      languages.joinToString(
        "\n",
        "<locale-config xmlns:android=\"http://schemas.android.com/apk/res/android\">\n",
        "\n</locale-config>\n",
      ) { "  <locale android:name=\"${it.name}\" />" }
    )
  }

  private fun flatten(prefix: String, node: Any?, add: (String, String) -> Unit) {
    when (node) {
      is Map<*, *> -> for ((k, v) in node) flatten(if (prefix.isEmpty()) "$k" else "$prefix.$k", v, add)
      is String -> add(prefix, node)
      else -> error("$prefix isn't text")
    }
  }

  /** [text] for inside a quoted resource, where spaces and apostrophes stand as they are. */
  private fun escape(text: String) =
    text
      .replace("\\", "\\\\")
      .replace("\"", "\\\"")
      .replace("\n", "\\n")
      .replace("&", "&amp;")
      .replace("<", "&lt;")

  private companion object {
    const val DEFAULT = "en"
  }
}

val generateStrings =
  tasks.register<GenerateStrings>("generateStrings") { locales = file("../../../assets/locales") }

/** Builds the app's own node, crates/strims-mobile. Cargo knows what is fresh. */
abstract class BuildNode @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
  @get:Internal abstract val script: RegularFileProperty
  @get:Internal abstract val sdk: DirectoryProperty
  @get:OutputDirectory abstract val libraries: DirectoryProperty

  init {
    outputs.upToDateWhen { false }
  }

  @TaskAction
  fun build() {
    exec.exec {
      environment("ANDROID_HOME", sdk.get().asFile.path)
      commandLine(script.get().asFile.path, "lib", libraries.get().asFile.path)
    }
  }
}

val buildNode =
  tasks.register<BuildNode>("buildNode") {
    script = file("../../../hack/android/node.sh")
    sdk = androidComponents.sdkComponents.sdkDirectory
  }

// Known to release builds alone: a new commit would make every other build's app and tests stale.
val revision =
  providers
    .exec {
      commandLine("git", "rev-parse", "--short=7", "HEAD")
      isIgnoreExitValue = true
    }
    .standardOutput
    .asText
    .map { it.trim() }

androidComponents.onVariants { variant ->
  val known = if (variant.buildType == "release") revision else providers.provider { "" }
  variant.buildConfigFields?.put("REVISION", known.map { BuildConfigField("String", "\"$it\"", null) })
  variant.sources.jniLibs?.addGeneratedSourceDirectory(buildNode, BuildNode::libraries)
  variant.sources.res?.addGeneratedSourceDirectory(generateStrings, GenerateStrings::resources)
}

wire {
  sourcePath { srcDir("../../../schema") }
  // The RPC envelope.
  sourcePath {
    srcDir("../../../crates/strims-proto/proto")
    include("rpc/rpc.proto")
  }
  kotlin { rpcRole = "none" }
}

dependencies {
  implementation(platform(libs.compose.bom))
  implementation(libs.compose.foundation)
  implementation(libs.activity.compose)
  implementation(libs.cast)
  implementation(libs.coil)
  implementation(libs.coil.gif)
  implementation(libs.coil.okhttp)
  implementation(libs.coroutines)
  implementation(libs.jna) { artifact { type = "aar" } }
  implementation(libs.media3.exoplayer)
  implementation(libs.media3.hls)
  implementation(libs.media3.okhttp)
  implementation(libs.media3.subtitles)
  implementation(libs.media3.ui)
  implementation(libs.okhttp)
  implementation(libs.wire.runtime)
  implementation(libs.zxing)
  testImplementation(platform(libs.compose.bom))
  testImplementation(libs.compose.ui.test)
  testImplementation(libs.jna)
  testImplementation(libs.junit)
  testImplementation(libs.media3.test)
  testImplementation(libs.robolectric)
  testImplementation(libs.roborazzi)
}

// The stories' baselines. recordRoborazziDebug writes them, verifyRoborazziDebug
// fails where a story has changed, and compareRoborazziDebug only shows it.
roborazzi { outputDir = file("src/test/screenshots") }

// The strims-svc binary the RPC tests run, and a host build of crates/strims-mobile
// (target/debug/libstrims_mobile.so); without them their tests are skipped.
tasks.withType<Test>().configureEach {
  val node = providers.environmentVariable("STRIMS_MOBILE")
  inputs.property("node", node).optional(true)
  val svc = providers.environmentVariable("STRIMS_SVC")
  inputs.property("svc", svc).optional(true)
  // What they hold too, or a pass of an earlier build would stand.
  inputs.files(listOf(node, svc).mapNotNull { it.orNull }).withPathSensitivity(PathSensitivity.NONE).withPropertyName("nodeFiles")
}

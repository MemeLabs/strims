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
    minSdk = 28
    targetSdk = 36
    versionCode = 1
    // What hack/android/node.sh builds for.
    ndk.abiFilters += "arm64-v8a"
    versionName = "0.1"
  }
  buildFeatures {
    buildConfig = true
    compose = true
  }
  // The stories' emotes and modifiers, those of the web's.
  sourceSets.getByName("debug") {
    assets.srcDir("../../../src/devtools/mocks/chat/emotes")
    assets.srcDir("../../../assets/chat/modifiers")
    assets.srcDir("../../../crates/strims-emote/tests/data")
  }
  // Without the libraries' other languages, which would win over a user's second choice.
  androidResources.localeFilters += file("../../../assets/locales").list().orEmpty()
  testOptions.unitTests.isIncludeAndroidResources = true
  // The node's library calls back into the copy of the app that loaded it last, and each mode has one of its own.
  testOptions.unitTests.all { it.systemProperty("robolectric.graphicsMode", "NATIVE") }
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
  /** node.sh's command. */
  @get:Input abstract val target: Property<String>
  @get:OutputDirectory abstract val libraries: DirectoryProperty

  init {
    outputs.upToDateWhen { false }
  }

  @TaskAction
  fun build() {
    exec.exec {
      environment("ANDROID_HOME", sdk.get().asFile.path)
      commandLine(script.get().asFile.path, target.get(), libraries.get().asFile.path)
    }
  }
}

tasks.withType<BuildNode>().configureEach {
  script = file("../../../hack/android/node.sh")
  sdk = androidComponents.sdkComponents.sdkDirectory
}

val buildNode = tasks.register<BuildNode>("buildNode") { target = "lib" }

/** This machine's build of it, for the tests. */
val buildHostNode =
  tasks.register<BuildNode>("buildHostNode") {
    target = "host"
    libraries = layout.buildDirectory.dir("hostNode")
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

// STRIMS_SVC is the strims-svc binary the RPC tests run; without it they are skipped.
tasks.withType<Test>().configureEach {
  val node = buildHostNode.flatMap { it.libraries.file("libstrims_mobile.so") }
  val library = layout.buildDirectory.file("hostNode/libstrims_mobile.so").get().asFile.path
  systemProperty("uniffi.component.strims_mobile.libraryOverride", library)
  val svc = providers.environmentVariable("STRIMS_SVC")
  inputs.property("svc", svc).optional(true)
  // What they hold too, or a pass of an earlier build would stand.
  inputs.files(node, listOfNotNull(svc.orNull)).withPathSensitivity(PathSensitivity.NONE).withPropertyName("nodeFiles")
}

plugins {
  alias(libs.plugins.android) apply false
  // On the classpath alone: it sets the version AGP's own Kotlin support uses.
  alias(libs.plugins.kotlin) apply false
  alias(libs.plugins.compose) apply false
  alias(libs.plugins.roborazzi) apply false
  alias(libs.plugins.wire) apply false
}
